mod scalar_build;
mod zed;
use oreslang_source_rs::{
    cfg, codegen, effects, flow, frontend, mir,
    profile::{self, BuildProfile},
    safety,
};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};

// Keep file reading and frontend parsing on exactly the same source-byte budget.
const MAX_SOURCE_BYTES: usize = frontend::MAX_SOURCE_BYTES;

// Only a declaration in token position can select the closed struct path.
// Do not route on comments, string contents or a coincidental ::make spelling.
#[cfg(feature = "struct-values")]
fn struct_entry(source: &str) -> bool {
    use atto_compiler::lexer::{lex, Tok};
    if source.len() > atto_compiler::SOURCE_CAP {
        return false;
    }
    let Ok(tokens) = lex(source) else {
        return false;
    };
    let word = |i: usize| match tokens.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s.as_str()),
        _ => None,
    };
    let member = if word(1) == Some("pub") { 2 } else { 1 };
    word(0) == Some("define")
        && (word(member) == Some("struct")
            || (matches!(word(member), Some("constructor" | "mtd"))
                && word(member + 1) == Some("on")))
}

fn canonical_destination(path: &str) -> Result<std::path::PathBuf, String> {
    let destination = Path::new(path);
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let directory = fs::canonicalize(parent).map_err(|e| e.to_string())?;
    let basename = destination
        .file_name()
        .ok_or("output requires a filename")?;
    let resolved = directory.join(basename);
    // Never follow the final output component, even for an existing path.
    // A symlink (including a dangling one) must not redirect compiler writes.
    match fs::symlink_metadata(&resolved) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err("refusing symlinked compiler output".into())
        }
        Ok(metadata) if !metadata.is_file() => Err("compiler output must be a regular file".into()),
        Ok(_) => Ok(resolved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(resolved),
        Err(error) => Err(error.to_string()),
    }
}

/// Publish a complete artifact with create-new staging and same-directory
/// rename. In particular, replacing a hardlinked destination must never
/// truncate its other link (which could be the source file).
fn publish_artifact(path: &str, bytes: &[u8]) -> Result<(), String> {
    let destination = canonical_destination(path)?;
    let parent = destination.parent().ok_or("output requires a parent")?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    for attempt in 0..64_u8 {
        let temporary = parent.join(format!(
            ".oresc-{}-{nonce}-{attempt}.tmp",
            std::process::id()
        ));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        };
        let result = (|| {
            file.write_all(bytes).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            // Recheck for a clear diagnostic. rename() replaces the final
            // directory entry without following its symlink in any case.
            canonical_destination(path)?;
            fs::rename(&temporary, &destination).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    Err("unable to allocate unique compiler artifact staging file".into())
}

#[cfg(all(
    feature = "native-session-v1",
    target_os = "linux",
    target_arch = "x86_64"
))]
mod native_session;

fn bounded_read(path: &str) -> Result<String, String> {
    String::from_utf8(bounded_bytes(path, MAX_SOURCE_BYTES)?).map_err(|e| e.to_string())
}

fn bounded_bytes(path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !before.is_file() {
        return Err("compiler input must be a regular non-symlink file".into());
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts.open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() {
        return Err("compiler input changed to a nonregular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != before.dev() || opened.ino() != before.ino() {
            return Err("compiler input changed before opening".into());
        }
    }
    let mut data = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > limit {
        return Err(format!("input exceeds {limit} byte admission budget"));
    }
    Ok(data)
}

fn new_output(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create_new(path).map_err(|e| e.to_string())?;
    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err.to_string());
    }
    Ok(())
}

// Driver-generated native artifact selection. Never interpret paths from the lock.
fn compile_locked(args: &[String]) -> Result<(), String> {
    let [source, out, lock, cache] = args else {
        return Err("expected SOURCE OUT LOCK CACHE".into());
    };
    let manifest = bounded_read(lock)?;
    let mut lines = manifest.lines();
    if lines.next() != Some("atto-native-lock-v1") {
        return Err("unknown native lock format".into());
    }
    let mut expanded = vec![source.clone(), out.clone()];
    let mut previous = "";
    for (index, pin) in lines.enumerate() {
        if index >= oreslang_source_rs::separate::MAX_PACKAGES
            || pin <= previous
            || pin.len() != 64
            || !pin
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err("invalid or unsorted native lock pin".into());
        }
        previous = pin;
        expanded.push(pin.to_owned());
        for suffix in ["atto.h", "o"] {
            let path = Path::new(cache).join(format!("{pin}.{suffix}"));
            expanded.push(path.to_str().ok_or("invalid cache path")?.to_owned());
        }
    }
    compile_packages(&expanded)
}

fn compile_packages(args: &[String]) -> Result<(), String> {
    let [source, out, triples @ ..] = args else {
        return Err("missing package inputs".into());
    };
    if triples.is_empty() {
        return Err("missing package inputs".into());
    }
    with_inputs(triples, false, |inputs| {
        publish_packages(source, out, inputs)
    })
}

fn publish_packages(
    source: &str,
    out: &str,
    inputs: &[oreslang_source_rs::separate::PackageInput<'_>],
) -> Result<(), String> {
    use oreslang_source_rs::separate;
    let app = separate::packages(inputs, &bounded_read(source)?)?;
    let dir = Path::new(out);
    fs::create_dir(dir).map_err(|e| e.to_string())?;
    let mut published = Vec::new();
    for (name, bytes) in inputs
        .iter()
        .map(|s| (format!("dep-{}.o", s.pin), s.object))
        .chain(std::iter::once(("app.o".to_string(), app.as_slice())))
    {
        let path = dir.join(name);
        if let Err(e) = new_output(&path, bytes) {
            for old in published {
                let _ = fs::remove_file(old);
            }
            let _ = fs::remove_dir(dir);
            return Err(e);
        }
        published.push(path);
    }
    Ok(())
}

fn separate(args: &[String]) -> Result<(), String> {
    use oreslang_source_rs::separate;
    let [mode, selector, package, rest @ ..] = args else {
        return Err("missing scalar package identity".into());
    };
    let provider = if selector == "pkg" {
        "zed"
    } else {
        selector
            .strip_prefix("pkg:")
            .ok_or("expected pkg or pkg:provider")?
    };
    match (mode.as_str(), rest) {
        ("--emit-library" | "--emit-library-v4", [source, out, triples @ ..]) => {
            let v4 = mode == "--emit-library-v4";
            let (header, bytes) = with_inputs(triples, v4, |inputs| {
                separate::library_with_inputs(provider, package, &bounded_read(source)?, inputs)
            })?;
            let (name, contract) = if v4 {
                (
                    "library.contract.json",
                    separate::interface::encode(&header)?,
                )
            } else {
                ("library.atto.h", header.clone())
            };
            let dir = Path::new(out);
            fs::create_dir(dir).map_err(|e| e.to_string())?;
            let obj = dir.join("library.o");
            // Publish header last in a fresh build directory.
            if let Err(e) = new_output(&obj, &bytes) {
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
            if let Err(e) = new_output(&dir.join(name), contract.as_bytes()) {
                let _ = fs::remove_file(obj);
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
            println!("{}", separate::artifact_pin(&header, &bytes));
            Ok(())
        }
        ("--use-pinned", [expected, header, object, source, out]) => {
            let object = bounded_bytes(object, separate::MAX_OBJECT_BYTES)?;
            let app = separate::pinned_consumer(
                provider,
                package,
                expected,
                &bounded_read(header)?,
                &object,
                &bounded_read(source)?,
            )?;
            let dir = Path::new(out);
            fs::create_dir(dir).map_err(|e| e.to_string())?;
            let dep = dir.join("library.o");
            if let Err(e) = new_output(&dep, &object) {
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
            if let Err(e) = new_output(&dir.join("app.o"), &app) {
                let _ = fs::remove_file(dep);
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
            Ok(())
        }
        ("--scalar-callers", [header, pairs @ ..]) => {
            let (pairs, extra) = pairs.as_chunks::<2>();
            if pairs.is_empty() || pairs.len() > 4096 || !extra.is_empty() {
                return Err("expected 1..4096 unit/source pairs".into());
            }
            let mut remaining = 4 * 1024 * 1024;
            let mut units = Vec::new();
            for [id, path] in pairs {
                let bytes = bounded_bytes(path, remaining.min(MAX_SOURCE_BYTES))?;
                remaining -= bytes.len();
                units.push((
                    id.as_str(),
                    String::from_utf8(bytes).map_err(|e| e.to_string())?,
                ));
            }
            println!(
                "{}",
                separate::scalar_callers(provider, package, &bounded_read(header)?, &units)?
            );
            Ok(())
        }
        ("--use-header", [header, source, out]) => {
            let bytes = separate::consumer(
                provider,
                package,
                &bounded_read(header)?,
                &bounded_read(source)?,
            )?;
            new_output(Path::new(out), &bytes)
        }
        _ => Err("invalid separate compilation arguments".into()),
    }
}

fn main() -> ExitCode {
    #[cfg(all(
        feature = "native-session-v1",
        target_os = "linux",
        target_arch = "x86_64"
    ))]
    if env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--native-session-v1")
    {
        let args: Vec<_> = env::args_os().skip(1).collect();
        return match native_session::emit(&args).and_then(|bytes| {
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes)
                .and_then(|_| out.flush())
                .map_err(|e| e.to_string())
        }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(2)
            }
        };
    }
    let raw_args: Vec<String> = env::args().collect();
    let result: Result<(), String> = (|| {
        match &raw_args[1..] {
            [mode, args @ ..] if mode == "--build-scalar" => return scalar_build::run(args),
            #[cfg(feature = "struct-values")]
            [mode, input, output] if mode == "--struct-values" => {
                let source = bounded_read(input)?;
                if canonical_destination(output)?
                    == fs::canonicalize(input).map_err(|e| e.to_string())?
                {
                    return Err("refusing to overwrite source with compiler output".into());
                }
                let bytes = oreslang_source_rs::compile_struct_values(&source)?;
                return publish_artifact(output, &bytes);
            }
            [mode, path] if mode == "--describe-header" => {
                println!(
                    "{}",
                    oreslang_source_rs::separate::describe_header(&bounded_read(path)?)?
                );
                return Ok(());
            }
            [mode, old, new] if mode == "--compare-headers" => {
                println!(
                    "{}",
                    oreslang_source_rs::separate::compare_headers(
                        &bounded_read(old)?,
                        &bounded_read(new)?
                    )?
                );
                return Ok(());
            }
            _ => {}
        }
        if let Some(mode @ ("--use-zed-lock" | "--use-zed-signed" | "--use-zed-registry")) =
            raw_args.get(1).map(String::as_str)
        {
            return zed::compile(mode, &raw_args[2..]);
        }
        if raw_args.get(1).is_some_and(|s| s == "--use-locked") {
            return compile_locked(&raw_args[2..]);
        }
        if raw_args.get(1).is_some_and(|s| s == "--use-packages") {
            return compile_packages(&raw_args[2..]);
        }
        if matches!(
            raw_args.get(1).map(String::as_str),
            Some(
                "--emit-library"
                    | "--emit-library-v4"
                    | "--use-header"
                    | "--use-pinned"
                    | "--scalar-callers"
            )
        ) {
            return separate(&raw_args[1..]);
        }
        let mut profile = BuildProfile::Dev;
        let mut profile_seen = false;
        let mut freestanding = false;
        let mut checked_i64 = false;
        let mut args = Vec::with_capacity(raw_args.len());
        args.push(raw_args[0].clone());

        for arg in raw_args.iter().skip(1) {
            if let Some(selected) = BuildProfile::parse_flag(arg) {
                if profile_seen {
                    return Err(
                        "--release, --strict-aot and --hard-rt are mutually exclusive".into(),
                    );
                }
                profile = selected;
                profile_seen = true;
            } else if arg == "--freestanding" {
                if freestanding {
                    return Err("duplicate --freestanding".into());
                }
                freestanding = true;
            } else if arg == "--checked-i64" {
                if checked_i64 {
                    return Err("duplicate --checked-i64".into());
                }
                checked_i64 = true;
            } else {
                args.push(arg.clone());
            }
        }

        // Independent Rust source-ID verification runs on THIS compiler's parsed
        // and type-checked MIR and emits a paired native object plus sidecar.
        // It deliberately does not claim logging syntax, probe insertion or JIT.
        if let [_, flag, input, registry, source_unit, object, map] = args.as_slice() {
            if flag == "--compile-with-source-ids" {
                if profile_seen || freestanding || checked_i64 {
                    return Err(
                        "source-ID object mode currently supports default scalar profile only"
                            .into(),
                    );
                }
                let input_id = fs::canonicalize(input).map_err(|e| e.to_string())?;
                let registry_id = fs::canonicalize(registry).map_err(|e| e.to_string())?;
                let package_root = fs::canonicalize(".").map_err(|e| e.to_string())?;
                // In this scalar candidate, logical units are relative to the
                // compiler's package-root working directory, not user-provided
                // arbitrary labels or aliases for a different file.
                if input_id != package_root.join(source_unit)
                    || !registry_id.starts_with(&package_root)
                {
                    return Err(
                        "source-ID path does not match physical package-root source or registry"
                            .into(),
                    );
                }
                let object_id = canonical_destination(object)?;
                let map_id = canonical_destination(map)?;
                if input_id == registry_id
                    || input_id == object_id
                    || input_id == map_id
                    || registry_id == object_id
                    || registry_id == map_id
                    || object_id == map_id
                {
                    return Err(
                        "source, registry, object and source map must be distinct files".into(),
                    );
                }
                let source = bounded_read(input)?;
                let registry_json = bounded_read(registry)?;
                let (bytes, source_map) = oreslang_source_rs::compile_with_source_ids(
                    &source,
                    source_unit,
                    &registry_json,
                )?;
                let map_bytes =
                    serde_json::to_vec_pretty(&source_map).map_err(|e| e.to_string())?;
                // Never replace an existing output (including hardlinks or
                // symlinks to a source). create_new makes the leaf check and
                // open one operation, unlike fs::write after canonicalize.
                // The two output files are deliberately not transactional.
                let mut object_file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(object)
                    .map_err(|e| format!("source-ID object output: {e}"))?;
                let mut map_file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(map)
                    .map_err(|e| format!("source-ID map output: {e}"))?;
                object_file.write_all(&bytes).map_err(|e| e.to_string())?;
                map_file.write_all(&map_bytes).map_err(|e| e.to_string())?;
                return Ok(());
            }
        }

        let (mode, input, output, effects_output, budget) = match args.as_slice() {
            [_, flag, input, object] if flag == "--checkpoint-v1" || flag == "--checkpoint-llvm-v1" =>
                (flag.as_str(), input.as_str(), Some(object.as_str()), None, None),
            [_, flag, input, object] if flag == "--actor-counter-v3" || flag == "--actor-counter-llvm-v3" =>
                (flag.as_str(), input.as_str(), Some(object.as_str()), None, None),
            [_, flag, input, object] if flag == "--actor-receive-v2" || flag == "--actor-receive-llvm-v2" =>
                (flag.as_str(), input.as_str(), Some(object.as_str()), None, None),
            [_, flag, input, object] if flag == "--actor-receive-v1" =>
                ("actor", input.as_str(), Some(object.as_str()), None, None),
            [_, flag, input] if flag == "--safety-ir" => ("safety", input.as_str(), None, None, None),
            [_, flag, input, units] if flag == "--safety-ir" => ("safety", input.as_str(), None, None,
                Some(units.parse::<u64>().map_err(|_| "invalid abstract compute budget")?)),
            [_, flag, units, input] if flag == "--flow" => ("flow", input.as_str(), None, None,
                Some(units.parse::<u64>().map_err(|_| "invalid abstract compute budget")?)),
            [_, flag, input] if flag == "--check" || flag == "--effects" || flag == "--static-facts" || flag == "--static-call-sites" =>
                (flag.as_str(), input.as_str(), None, None, None),
            [_, flag, input, object, effects] if flag == "--compile-with-effects" =>
                (flag.as_str(), input.as_str(), Some(object.as_str()), Some(effects.as_str()), None),
            [_, flag, input] if flag == "--cfg-ir" => ("cfg", input.as_str(), None, None, None),
            [_, flag, input, units] if flag == "--cfg-ir" => ("cfg", input.as_str(), None, None,
                Some(units.parse::<u64>().map_err(|_| "invalid abstract compute budget")?)),
            [_, input, output] if !input.starts_with("--") =>
                ("object", input.as_str(), Some(output.as_str()), None, None),
            _ => return Err("usage: oresc --checkpoint-v1 <counter.atto> <out.o> | --checkpoint-llvm-v1 <counter.atto> <out.ll> | oresc --actor-counter-v3 <component.atto> <out.o> | oresc --actor-counter-llvm-v3 <component.atto> <out.ll> | oresc --actor-receive-v2 <component.atto> <out.o> | oresc --actor-receive-llvm-v2 <component.atto> <out.ll> | oresc --actor-receive-v1 <component.atto> <out.o> | oresc --compile-with-source-ids <source.atto> <registry.json> <logical/source.atto> <out.o> <out.map.json> | oresc [--release|--strict-aot|--hard-rt] [--freestanding] [--checked-i64] --safety-ir <source.ores> [abstract-budget] | --flow <max-uninterrupted-units> <source.ores> | --check <source.ores> | --effects <source.ores> | --static-facts <source.ores> | --static-call-sites <source.ores> | --cfg-ir <source.ores> [abstract-budget] | --compile-with-effects <source.ores> <out.o> <out.json> | <source.ores> <out.o>".into()),
        };
        // Current analysis exporters model only linear scalar computations.
        // Refuse to issue falsely complete facts for checked overflow traps.
        if mode == "--static-call-sites" && (profile_seen || freestanding || checked_i64) {
            return Err("call-site inventory requires the default scalar profile".into());
        }
        if checked_i64 && mode != "object" {
            return Err("--checked-i64 cannot be combined with safety/effect/CFG/fact export: conditional overflow traps are not yet modeled".into());
        }
        let source_id = fs::canonicalize(input).map_err(|e| e.to_string())?;
        let object_id = if let Some(path) = output {
            let out = canonical_destination(path)?;
            if out == source_id {
                return Err("refusing to overwrite source with compiler output".into());
            }
            Some(out)
        } else {
            None
        };
        if let Some(path) = effects_output {
            let facts_id = canonical_destination(path)?;
            if facts_id == source_id || object_id.as_ref() == Some(&facts_id) {
                return Err("source, object and effect output files must be distinct".into());
            }
        }
        // Bound both ordinary and paired compiler invocations before tokenization.
        let mut bytes = Vec::new();
        fs::File::open(input)
            .map_err(|e| e.to_string())?
            .take(MAX_SOURCE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_SOURCE_BYTES {
            return Err(format!(
                "source too large: exceeds {MAX_SOURCE_BYTES}-byte admission budget"
            ));
        }
        // Decide the byte budget before UTF-8 decoding, even when the bounded
        // read ends inside a multibyte character.
        let source = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        #[cfg(feature = "struct-values")]
        if mode == "object"
            && !profile_seen
            && !freestanding
            && Path::new(input).extension().and_then(|s| s.to_str()) == Some("atto")
            && struct_entry(&source)
        {
            // Reuse admission and publication from the explicit driver.
            // A rejected struct never falls back to the scalar parser.
            let object = oreslang_source_rs::compile_struct_values(&source)?;
            return publish_artifact(output.ok_or("missing object destination")?, &object);
        }
        if matches!(
            mode,
            "actor"
                | "--checkpoint-v1"
                | "--checkpoint-llvm-v1"
                | "--actor-counter-v3"
                | "--actor-counter-llvm-v3"
                | "--actor-receive-v2"
                | "--actor-receive-llvm-v2"
        ) {
            if profile_seen || freestanding || checked_i64 {
                return Err("actor receive has a dedicated checked profile".into());
            }
            let object = match mode {
                "--checkpoint-v1" | "--checkpoint-llvm-v1" => {
                    frontend::checkpoint::compile(&source, mode == "--checkpoint-llvm-v1")?
                }
                "--actor-counter-v3" => frontend::actor_receive::compile_counter(&source, false)?,
                "--actor-counter-llvm-v3" => {
                    frontend::actor_receive::compile_counter(&source, true)?
                }
                "--actor-receive-v2" => frontend::actor_receive::compile_v2(&source)?,
                "--actor-receive-llvm-v2" => frontend::actor_receive::emit_llvm_v2(&source)?,
                _ => frontend::actor_receive::compile(&source)?,
            };
            return publish_artifact(output.ok_or("missing actor output")?, &object);
        }
        if matches!(mode, "object" | "--check") {
            if let Some(app) = frontend::actor_application::parse(&source)? {
                if profile_seen || freestanding || checked_i64 {
                    return Err("E_ACTOR_APP unsupported profile".into());
                }
                if mode == "--check" {
                    println!("OK: one-message actor application");
                    return Ok(());
                }
                return publish_artifact(output.ok_or("missing actor output")?, &app.object()?);
            }
        }
        let parsed = frontend::parse(&source).map_err(|e| e.to_string())?;
        let checked = mir::lower(parsed).map_err(|e| e.to_string())?;
        let _freestanding = freestanding;
        let checked = profile::apply(checked, profile)?;
        // Parser/type checking can admit ternaries, but legacy analysis modes
        // have no branch-sensitive CFG or effect semantics. Do not certify them.
        if mir::uses_typed_conditionals(&checked) && mode != "object" && mode != "--check" {
            return Err(
                "typed conditional branch effects are not modeled; refusing analyzer export".into(),
            );
        }
        if mode == "--compile-with-effects" {
            let object = codegen::emit_object(&checked)?;
            let facts = effects::export_effect_ir_checked(&checked)?;
            let serialized = serde_json::to_vec(&facts).map_err(|e| e.to_string())?;
            // All compilation completes before writing either artifact. These
            // two individually atomic file publishes are not a joint transaction.
            publish_artifact(output.ok_or("missing native output")?, &object)?;
            publish_artifact(effects_output.ok_or("missing effect output")?, &serialized)?;
        } else {
            match mode {
                "--check" => println!("OK: {} function(s)", checked.functions.len()),
                "safety" => println!(
                    "{}",
                    serde_json::to_string_pretty(&safety::export_safety_ir(&checked, budget))
                        .map_err(|e| e.to_string())?
                ),
                "flow" => println!(
                    "{}",
                    serde_json::to_string_pretty(&flow::export_scalar_flow(
                        &checked,
                        budget.ok_or("missing abstract work budget")?
                    )?)
                    .map_err(|e| e.to_string())?
                ),
                "cfg" => println!(
                    "{}",
                    serde_json::to_string_pretty(&cfg::export_cfg_v2(&checked, budget)?)
                        .map_err(|e| e.to_string())?
                ),
                "--static-call-sites" => println!(
                    "{}",
                    serde_json::to_string(&oreslang_source_rs::static_facts::static_call_sites_v1(
                        &source
                    )?)
                    .map_err(|e| e.to_string())?
                ),
                "--static-facts" => println!(
                    "{}",
                    serde_json::to_string(&oreslang_source_rs::static_facts::export(
                        &checked, &source
                    )?)
                    .map_err(|e| e.to_string())?
                ),
                "--effects" => println!(
                    "{}",
                    serde_json::to_string_pretty(&effects::export_effect_ir_checked(&checked)?)
                        .map_err(|e| e.to_string())?
                ),
                _ => {
                    // Structural recursion/resource budget gate, not a
                    // branch-sensitive effect or exception certificate.
                    effects::check_tree_budget(&checked)?;
                    let bytes = if checked_i64 {
                        codegen::emit_object_checked_i64(&checked)?
                    } else {
                        if !mir::uses_typed_conditionals(&checked) {
                            effects::export_effect_ir_checked(&checked)?;
                        }
                        codegen::emit_object(&checked)?
                    };
                    publish_artifact(output.ok_or("missing output path")?, &bytes)?;
                }
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("oresc: {error}");
            ExitCode::from(1)
        }
    }
}

fn with_inputs<T>(
    triples: &[String],
    v4: bool,
    f: impl FnOnce(&[oreslang_source_rs::separate::PackageInput<'_>]) -> Result<T, String>,
) -> Result<T, String> {
    use oreslang_source_rs::separate::{self, PackageInput};
    let (triples, remainder) = triples.as_chunks::<3>();
    if triples.len() > separate::MAX_PACKAGES || !remainder.is_empty() {
        return Err("expected 1..16 sets of PIN HEADER OBJECT".into());
    }
    let mut remaining = separate::TOTAL_OBJECT_BYTES;
    let mut snapshots = Vec::new();
    for triple in triples {
        let header = if v4 {
            let text = String::from_utf8(bounded_bytes(&triple[1], separate::interface::LIMIT)?)
                .map_err(|e| e.to_string())?;
            separate::interface::recover(&text)?
        } else {
            bounded_read(&triple[1])?
        };
        let object = bounded_bytes(&triple[2], remaining.min(separate::MAX_OBJECT_BYTES))?;
        remaining -= object.len();
        snapshots.push((triple[0].as_str(), header, object));
    }
    snapshots.sort_by_key(|s| s.0);
    let inputs: Vec<_> = snapshots
        .iter()
        .map(|(pin, header, object)| PackageInput {
            pin,
            header,
            object,
        })
        .collect();
    f(&inputs)
}
