//! Native CLI for browser-guest Wasm compilation.
//! Single source: attoc input.atto [-o out.wasm]
//!   The project root for ./, ../ imports and `use default namespace` is the
//!   directory of the nearest .atto.pkg.toml above input.atto (or, with none,
//!   input.atto's own directory). The working directory only resolves a
//!   relative input path; it is never used as the project root.
//! Report-only bounded scalar arithmetic: attoc --verify-audit-scalar-v1 FILE UNIT CALLABLE
//! Fixed array bounds: attoc --verify-bounds-v1 report|require FILE CALLABLE [-o out.wasm]
//! Partial escape evidence: attoc --escape-new-seed-v1 FILE UNIT
//! Explicit package linkage: --link=static (single linked guest); dynamic/hybrid unsupported.
//! Syntax check: attoc --check input.atto
//! Linked package: attoc --package-root DIR --entry src/main.atto [-o out.wasm]
//! Discovered package: attoc --package path/to/main.atto [-o out.wasm]
//! Borrow conformance (single source or package modes), extra flags:
//!   --borrow-report OUT.jsonl --compiler-git-sha <40 hex> [--case ID]
//!   writes atto-borrow-backend-report-v1 lines for atto-borrow-conform cross-check.
//! AttoIndex facts (single source / --check), extra flags:
//!   --index OUT.jsonl [--index-unit LOGICAL/PATH.atto] [--compiler-git-sha <40 hex>]
//!   writes atto-index-facts-v1 lines (diagnostic header only on rejection).
//!   With --check, a file that declares no main is checked as a library and its
//!   header carries "library":true. Every other mode still requires main.
//! Coverage instrumentation (single source), extra flags:
//!   --coverage=full --coverage-map MAP.json [--index-unit PATH] -o out.wasm
//!   exports saturating counters __atto_cov_<n>; MAP.json is an atto-coverage v1 map.
//!   Experimental --coverage-site-getters instead exports read-only () -> i64
//!   __atto_cov_site_<n> functions and atto.coverage.sites.v1 metadata.
//! PR analysis: --coverage-git-tree FULL_OID additionally requires --index and
//!   --index-unit. This is an operator-declared tree, not Git membership proof.
//! Generated interfaces: attoc --emit-header=atto|c, --emit-abi or
//!   --emit-interface, then [--unit core/cmp] input.atto. Writes .attoh, .atto.h,
//!   .attoabi or .attoi text to stdout for a unit whose public functions use only int and bool.
//! Actor hot upgrade (CBC21): --actor-state-manifest=PATH records actor state;
//!   --upgrade-from=PATH refuses a version whose state cannot be derived from it.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
mod attoc_publish;

fn root_error(code: &'static str, message: impl Into<String>) -> atto_compiler::Diagnostic {
    atto_compiler::Diagnostic::new(atto_compiler::Pos { line: 1, col: 1 }, code, message)
}

/// The project root chosen for a single-source compile.
struct SourceRoot {
    /// Canonical root directory: imports may not resolve outside it.
    root: PathBuf,
    /// Root-relative path of the source, used for imports and `use default namespace`.
    logical: PathBuf,
    /// Whether the root came from a `.atto.pkg.toml` rather than the file's directory.
    manifest: bool,
}

/// Select the project root for a single-source compile from the source file's
/// own location, never from the caller's working directory (spec/09 "Project
/// root and resolver safety"; language/namespace-modes-v2.md). The root is the
/// directory of the nearest `.atto.pkg.toml` above the file; with no manifest
/// it is the file's own directory. A manifest found here must still be a
/// bounded, regular, valid manifest: an invalid one fails closed instead of
/// being skipped (spec/09: an invalid canonical manifest MUST fail closed).
///
/// The source's identity is the place it was named at, not a symlink target:
/// only its directory is canonicalized (as the working directory was before),
/// and the file name is kept as given.
fn source_root(source_path: &Path) -> Result<SourceRoot, atto_compiler::Diagnostic> {
    let file_name = source_path.file_name()
        .ok_or_else(|| root_error("E_IMPORT_PATH", "source path does not name a file"))?;
    let directory = match source_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let parent = directory.canonicalize()
        .map_err(|e| root_error("E_IMPORT_PATH", format!("cannot canonicalize source directory: {e}")))?;
    let mut current = Some(parent.as_path());
    for _ in 0..atto_compiler::package_resolver::MAX_MANIFEST_ANCESTORS {
        let Some(dir) = current else {
            // Reached the filesystem root without a manifest.
            return Ok(SourceRoot { logical: PathBuf::from(file_name), root: parent, manifest: false });
        };
        let marker = dir.join(".atto.pkg.toml");
        match std::fs::symlink_metadata(&marker) {
            Ok(meta) => {
                // Name the manifest: it may be far above the source being compiled.
                let at = marker.display();
                let max = atto_compiler::package_resolver::MAX_MANIFEST as u64;
                if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max {
                    return Err(root_error("E_MANIFEST",
                        format!("{at}: manifest must be a bounded, regular non-symlink file")));
                }
                let mut text = String::new();
                std::fs::File::open(&marker)
                    .and_then(|f| f.take(max + 1).read_to_string(&mut text))
                    .map_err(|e| root_error("E_MANIFEST", format!("{at}: cannot read manifest: {e}")))?;
                if text.len() as u64 > max {
                    return Err(root_error("E_MANIFEST", format!("{at}: manifest exceeds its byte limit")));
                }
                atto_compiler::package_resolver::parse_package_manifest(&text)
                    .map_err(|d| root_error(d.code, format!("{at}: {}", d.message)))?;
                let relative = parent.strip_prefix(dir)
                    .map_err(|_| root_error("E_IMPORT_PATH", "source escapes its project root"))?;
                return Ok(SourceRoot { logical: relative.join(file_name), root: dir.to_path_buf(), manifest: true });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(root_error("E_MANIFEST",
                format!("cannot inspect ancestor package manifest: {e}"))),
        }
        current = dir.parent();
    }
    Err(root_error("E_MANIFEST", "package root discovery exceeded ancestor budget"))
}

/// The file to show for an error: the one the linker found, written like the
/// entry file was on the command line, or else the entry file.
fn error_place(entry: &str, d: &atto_compiler::Diagnostic) -> String {
    let Some(file) = d.file.as_deref() else { return entry.to_owned() };
    if file.starts_with('@') { return file.to_owned(); }
    let Ok(found) = source_root(Path::new(entry)) else { return file.to_owned() };
    if Path::new(file) == found.logical { return entry.to_owned(); }
    match found.logical.to_str().and_then(|logical| entry.strip_suffix(logical)) {
        Some(root) => format!("{root}{file}"),
        None => found.root.join(file).display().to_string(),
    }
}

/// The directory a source's unit key is relative to, when the key is a suffix
/// of where the source really is.
fn unit_root(source: &Path, unit: &Path) -> Option<(PathBuf, PathBuf)> {
    if !source.ends_with(unit) { return None; }
    let root = source.ancestors().nth(unit.components().count())?;
    Some((root.to_path_buf(), unit.to_path_buf()))
}

/// Read one imported file. Only canonical paths inside the project root are
/// admitted, and never more than the compiler's own source byte cap.
fn read_import(root: &Path, path: &Path) -> std::io::Result<String> {
    let denied = |text: String| std::io::Error::new(std::io::ErrorKind::PermissionDenied, text);
    atto_compiler::project_root_import::require_exact_spelling(root, path)?;
    let resolved = root.join(path).canonicalize()?;
    let inside = resolved.strip_prefix(root)
        .map_err(|_| denied("import resolves outside project root".into()))?;
    // The spelled path and the file it really names must both stay in this package.
    for place in [path, inside] {
        if let Some(package) = atto_compiler::project_root_import::nested_package(root, place) {
            return Err(denied(format!("import enters the nested package '{}'", package.display())));
        }
    }
    // Read at most SOURCE_CAP+1 bytes: importing a huge
    // dependency must never allocate its entire contents
    // before the lexer can enforce the byte admission cap.
    let mut data = String::new();
    std::fs::File::open(resolved)?
        .take((atto_compiler::SOURCE_CAP + 1) as u64)
        .read_to_string(&mut data)?;
    if data.len() > atto_compiler::SOURCE_CAP {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData,
            "imported source exceeds compiler byte limit"));
    }
    Ok(data)
}

enum Input {
    Single(String),
    Check(String),
    Discovered(String),
    Package { root: String, entry: String },
    LockedPackage { root: String, entry: String, digest: String },
}

fn usage() -> ExitCode {
    eprintln!("usage: attoc --durable-scalar-v1 <input.atto> -o out.wasm\n       attoc --scalar-rewrite-compare-v1 BEFORE AFTER UNIT COMPILER_GIT_SHA\n       attoc --scalar-call-footprint-v1 FILE UNIT COMPILER_GIT_SHA\n       attoc --verify-bounds-v1 report|require FILE CALLABLE [-o out.wasm]\n       attoc --durable-counter-actor-v1 <input.atto> -o out.wasm\n       attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions|--coverage=full|--typed-overflow-recovery-v1] <input.atto> [-o out.wasm] [--link=static]\n       attoc --regex-pattern-v1 <input.atto> -o out.wasm\n       attoc --checked-task-wakes-v1 <input.atto> -o out.wasm\n       attoc --check <input.atto> [--index OUT --index-unit UNIT [--compiler-git-sha SHA]]\n       attoc --index-scopes MANIFEST OUT\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto --trusted-lock-sha256 DIGEST [-o out.wasm]");
    eprintln!("       attoc --return-clause-report <input.atto> UNIT COMPILER_SHA CONFIG_SHA256 SNAPSHOT_SHA256");
    eprintln!("       attoc --emit-header=atto|--emit-header=c|--emit-abi|--emit-interface [--unit LAYER/NAME] <input.atto>");
    eprintln!("       attoc --private-scalar-memory-v1 <input.atto> -o out.wasm");
    eprintln!("       attoc --mobile-step-v1 <input.atto> [-o out.wasm]");
    eprintln!("       attoc --single-source <input.atto> [-o out.wasm]");
    eprintln!("       attoc [--actor-state-manifest=PATH] [--upgrade-from=PATH] [--check] <input.atto> [-o out.wasm]");
    eprintln!("       attoc --test <input.atto> -o DIRECTORY");
    eprintln!("       options for #[cfg(...)]: [--release] [--feature=NAME[=on|off]] [--target-os=linux|macos|freebsd|windows]");
    ExitCode::from(2)
}

fn read_state_manifest(path: &str) -> Result<Vec<atto_compiler::actor_state_manifest_v1::ActorState>, String> {
    use atto_compiler::actor_state_manifest_v1 as state;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(state::MAX_BYTES as u64 + 1).read_to_string(&mut text))
        .map_err(|error| format!("cannot read the previous actor state manifest: {error}"))?;
    state::parse(&text)
}

/// The same existing file, or the same spelling when neither exists yet.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

// Closed scalar check pilot: no imports, generated tokens or package-relative
// remapping. Unsupported profiles cannot claim an exact source rejection.
fn portable_identifier(s: &str) -> bool {
    let mut bytes=s.bytes();
    s.len()<=128 && bytes.next().is_some_and(|b|b.is_ascii_alphabetic()||b==b'_')
        && bytes.all(|b|b.is_ascii_alphanumeric()||b==b'_')
}
fn json_failure(code: &str, phase: &str, message: &str) -> ExitCode {
    // These three values are fixed literals at all callsites.
    eprintln!("{{\"schemaVersion\":1,\"code\":\"{code}\",\"severity\":\"error\",\"phase\":\"{phase}\",\"message\":\"{message}\",\"subject\":null,\"primary\":null,\"related\":[],\"fixes\":[]}}");
    ExitCode::from(2)
}
fn json_check(args: &[String]) -> ExitCode {
    use atto_compiler::lexer::Tok;
    let unsupported=||json_failure("ATTO-E-CAPABILITY-UNSUPPORTED","capability","Portable diagnostic mapping unavailable in this closed scalar profile.");
    let io=||json_failure("ATTO-E-IO","io","Source input unavailable.");
    if args.len()!=3||args[1]!="--check" {return unsupported();}
    let path=Path::new(&args[2]);
    let Some(file)=path.file_name().and_then(|s|s.to_str()) else{return io();};
    let Some(stem)=file.strip_suffix(".atto") else{return io();};
    if !portable_identifier(stem)||!std::fs::symlink_metadata(path).is_ok_and(|m|m.is_file()){return io();}
    let mut source=String::new();
    if std::fs::File::open(path).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err()
        ||source.len()>atto_compiler::SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){return io();}
    let Ok(tokens)=atto_compiler::lexer::lex(&source) else{return unsupported();};
    let t:Vec<&Tok>=tokens.iter().map(|t|&t.tok).collect();
    // Admit exactly the initial common-source profile; no claims for transformed positions.
    if !matches!(t.as_slice(),[Tok::Ident(a),Tok::Ident(b),Tok::Ident(c),Tok::LParen,Tok::RParen,Tok::Colon,Tok::Ident(d),Tok::LBrace,Tok::Ident(e),Tok::Ident(_)|Tok::Int(Some(_)),Tok::Semi,Tok::RBrace,Tok::Eof] if a=="pub"&&b=="fnc"&&c=="main"&&d=="int"&&e=="return") {
        return unsupported();
    }
    match atto_compiler::compile(&source) {
        Ok(_)=>ExitCode::SUCCESS,
        Err(d)=>{
            let Tok::Ident(name)=&tokens[9].tok else{return unsupported();};
            if d.code!="E_UNBOUND"||d.unresolved_identifier.as_deref()!=Some(name.as_str())||
                d.pos!=tokens[9].pos||d.pos.line==0||d.pos.col==0||!portable_identifier(name){return unsupported();}
            // The lexer positions are one-based Unicode scalar columns, not byte indices.
            let Some(line)=source.split_inclusive('\n').nth((d.pos.line-1) as usize) else{return unsupported();};
            let line_start=source.split_inclusive('\n').take((d.pos.line-1) as usize).map(str::len).sum::<usize>();
            let Some((column,_))=line.char_indices().nth((d.pos.col-1) as usize) else{return unsupported();};
            let start=line_start+column;
            let end=start+name.len();
            if source.get(start..end)!=Some(name.as_str()){return unsupported();}
            eprintln!("{{\"schemaVersion\":1,\"code\":\"ATTO-E-NAME-UNRESOLVED\",\"severity\":\"error\",\"phase\":\"resolve\",\"message\":\"Cannot resolve name '{name}'.\",\"subject\":\"{name}\",\"primary\":{{\"file\":\"{file}\",\"startByte\":{start},\"endByte\":{end}}},\"related\":[],\"fixes\":[]}}");
            ExitCode::from(1)
        }
    }
}

fn read_diagnostic_source(path: &str) -> std::io::Result<String> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "regular source file required"));
    }
    let mut source = String::new();
    std::fs::File::open(path)?.take((atto_compiler::SOURCE_CAP + 1) as u64).read_to_string(&mut source)?;
    if source.len() > atto_compiler::SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid source"));
    }
    Ok(source)
}
fn write_diagnostic_report(result: Result<(bool, String), &'static str>) -> ExitCode {
    use std::io::Write;
    match result {
        Ok((accepted, report)) => {
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{report}").and_then(|_| out.flush()).is_err() {
                ExitCode::from(2)
            } else if accepted { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Err(message) => { eprintln!("{message}"); ExitCode::from(2) }
    }
}
// The orchestrator must independently verify this tree and source membership.
// A bare full Git OID and a sha256: single-file digest are different domains.
fn valid_pr_tree(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}
fn valid_pr_unit(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && s.ends_with(".atto")
        && !s.contains('\\') && !s.contains(':') && !s.chars().any(char::is_control)
        && s.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

// Only the closed parser can admit a regex guest. It consumes the entire
// source through EOF. A spelling in a comment or string is insufficient.
// On rejection, retain the profile diagnostic for typed regex declarations.
// The ordinary lexer cannot read decimal interpolation in the function body.
fn closed_regex(source: &str) -> Option<Result<Vec<u8>, atto_compiler::Diagnostic>> {
    use atto_compiler::lexer::{lex, Tok};
    if source.len() > atto_compiler::SOURCE_CAP || !source.contains("Regex") || !source.contains("regex!") {
        return None;
    }
    let result = atto_compiler::regex_pattern_v1::compile(source);
    if result.is_ok() {
        return Some(result);
    }
    let header = source.split_once("@|").map_or(source, |(prefix, _)| prefix);
    let tokens = lex(header).ok()?;
    let mut it = tokens.iter().map(|t| &t.tok);
    matches!((it.next(), it.next()), (Some(Tok::Ident(a)), Some(Tok::Ident(b)))
        if a == "const" && (b == "Regex" || (b == "Pattern" &&
            it.any(|t| matches!(t, Tok::Ident(s) if s == "Regex"))))).then_some(result)
}

fn bounds_command(args: &[String]) -> ExitCode {
    use atto_compiler::BoundsPolicy;
    use std::io::Write;
    let [mode, input, callable, rest @ ..] = args else { return usage(); };
    let output = match rest {
        [] => None,
        [flag, path] if flag == "-o" && mode != "report" => Some(path),
        _ => return usage(),
    };
    let policy = match mode.as_str() {
        "report" => BoundsPolicy::Report,
        "require" => BoundsPolicy::Require,
        _ => return usage(),
    };
    let mut source = String::new();
    if let Err(error) = std::fs::File::open(input).and_then(|file| {
        file.take((atto_compiler::SOURCE_CAP + 1) as u64).read_to_string(&mut source)
    }) {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    let (guest, sites) = match atto_compiler::compile_with_gradual_bounds(&source, callable, policy) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };
    let written = if mode == "report" {
        let rows = sites.iter().map(|site| {
            let result = if site.proved() { "proved" } else { "unresolved" };
            format!(
                r#"{{"line":{},"column":{},"index_min":"{}","index_max":"{}","length":{},"receiver":"{}","access":"get","result":"{}","runtime_check":"retained"}}"#,
                site.pos.line, site.pos.col, site.index_lo, site.index_hi, site.length, site.receiver, result,
            )
        }).collect::<Vec<_>>().join(",");
        writeln!(std::io::stdout().lock(), r#"{{"schema":"atto-gradual-bounds-v1","producer":"atto-source.rs","callable":"{}","source_sha256":"{}","obligations":[{}]}}"#,
            callable, atto_compiler::sha256::hex_digest(source.as_bytes()), rows)
    } else if let Some(path) = output {
        std::fs::write(path, guest)
    } else {
        std::io::stdout().lock().write_all(&guest)
    };
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => { eprintln!("{error}"); ExitCode::from(2) }
    }
}

/// `--emit-header=atto|c`, `--emit-abi` and `--emit-interface`: one generated interface file on
/// stdout, written only after the whole unit was checked.
fn interface_command(raw: &[String]) -> ExitCode {
    use atto_compiler::interface_header::Interface;
    let render: fn(&Interface) -> String = match raw[0].as_str() {
        "--emit-header=atto" => Interface::attoh,
        "--emit-header=c" => Interface::c_header,
        "--emit-abi" => Interface::attoabi,
        "--emit-interface" => Interface::attoi,
        _ => return usage(),
    };
    let (unit, input) = match &raw[1..] {
        [input] if !input.starts_with('-') => (None, input),
        [flag, unit, input] if flag == "--unit" && !input.starts_with('-') => (Some(unit.as_str()), input),
        _ => return usage(),
    };
    let source = match read_diagnostic_source(input) {
        Ok(source) => source,
        Err(e) => { eprintln!("{input}: {e}"); return ExitCode::from(2); }
    };
    match atto_compiler::interface_header::interface(&source, unit) {
        Ok(interface) => {
            use std::io::Write as _;
            let mut out = std::io::stdout().lock();
            match out.write_all(render(&interface).as_bytes()).and_then(|_| out.flush()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::from(2),
            }
        }
        Err(d) => { eprintln!("{input}:{d}"); ExitCode::from(1) }
    }
}

/// Write the namespaces a package exports, for `atto-index update
/// --package-scopes`. The digest names the exact manifest bytes that were read.
#[cfg(not(target_arch = "wasm32"))]
fn index_scopes(manifest: &str, output: &str) -> Result<(), String> {
    use atto_compiler::package_resolver::{parse_package_manifest, MAX_MANIFEST};
    use std::io::Write;
    let mut source = String::new();
    std::fs::File::open(manifest).and_then(|f| f.take(MAX_MANIFEST as u64 + 1).read_to_string(&mut source))
        .map_err(|e| format!("{manifest}: {e}"))?;
    let package = parse_package_manifest(&source).map_err(|d| format!("{manifest}: {}", d.render()))?;
    let mut text = format!("atto-index-scopes-v1\t{}\t{}\n",
        atto_compiler::sha256::hex_digest(source.as_bytes()), package.identity());
    for (namespace, entry) in package.namespace_entries() {
        text.push_str(&format!("{namespace}\t{entry}\n"));
    }
    std::fs::File::create_new(output).and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() })
        .map_err(|e| format!("{output}: {e}"))
}

/// Takes the options that set the build configuration for `#[cfg(...)]` out of the arguments.
fn build_configuration(raw: Vec<String>) -> Result<(Vec<String>, atto_compiler::build_config::BuildConfig), String> {
    let mut config = atto_compiler::build_config::BuildConfig::default();
    let mut rest = Vec::new();
    for a in raw {
        if a == "--release" {
            if config.release { return Err("--release is given twice".into()); }
            config.release = true;
        } else if let Some(feature) = a.strip_prefix("--feature=") {
            let (name, on) = match feature.split_once('=') {
                None | Some((_, "on")) => (feature.split('=').next().unwrap_or_default(), true),
                Some((name, "off")) => (name, false),
                Some(_) => return Err(format!("--feature={feature}: expected NAME, NAME=on or NAME=off")),
            };
            if name.is_empty() { return Err("--feature needs a name".into()); }
            if config.features.insert(name.to_owned(), on).is_some() { return Err(format!("the feature '{name}' is given twice")); }
        } else {
            if let Some(os) = a.strip_prefix("--target-os=") { config.os = atto_compiler::build_config::operating_system(os); }
            rest.push(a);
        }
    }
    Ok((rest, config))
}

/// `attoc --test INPUT -o DIR`: writes one program for each test, and `tests.json`, which lists them.
fn compile_tests(input: &str, directory: &str, config: &atto_compiler::build_config::BuildConfig) -> ExitCode {
    let Ok(Ok(source)) = std::fs::read(input).map(String::from_utf8) else {
        eprintln!("{input}: cannot read UTF-8 source");
        return ExitCode::from(2);
    };
    let compile = |source: &str| -> Result<Vec<u8>, atto_compiler::Diagnostic> {
        let SourceRoot { root, logical, .. } = source_root(Path::new(input))?;
        let imports = atto_compiler::lexer::scan(source)?.iter()
            .any(|t| matches!(&t.tok, atto_compiler::lexer::Tok::Ident(s) if s == "import"));
        if imports { atto_compiler::compile_with_imports(source, &logical, |path| read_import(&root, path)) }
        else { atto_compiler::compile_with_path(source, &logical) }
    };
    let programs = atto_compiler::atto_test::find(&source, config).and_then(|tests| tests.cases().iter()
        .map(|case| Ok((case.clone(), tests.compile(case, config, compile)?))).collect::<Result<Vec<_>, _>>());
    let programs = match programs {
        Ok(programs) => programs,
        Err(d) => { eprintln!("{input}: {d}"); return ExitCode::from(1); }
    };
    if programs.is_empty() { eprintln!("{input}: this file has no #[test]"); return ExitCode::from(1); }
    let list = programs.iter().enumerate().map(|(i, (case, _))|
        format!("  {{\"name\": \"{}\", \"line\": {}, \"program\": \"{i}.wasm\"}}", case.name, case.pos.line)).collect::<Vec<_>>();
    let directory = Path::new(directory);
    let written = std::fs::create_dir_all(directory).and_then(|()| programs.iter().enumerate()
        .try_for_each(|(i, (_, wasm))| std::fs::write(directory.join(format!("{i}.wasm")), wasm)))
        .and_then(|()| std::fs::write(directory.join("tests.json"), format!("[\n{}\n]\n", list.join(",\n"))));
    if let Err(e) = written { eprintln!("{}: {e}", directory.display()); return ExitCode::from(2); }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let (raw, config) = match build_configuration(std::env::args().skip(1).collect()) {
        Ok(found) => found,
        Err(message) => { eprintln!("{message}"); return ExitCode::from(2); }
    };
    atto_compiler::build_config::set(config.clone());
    if let [flag, input, rest @ ..] = raw.as_slice() {
        if flag == "--test" {
            let rest: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--target-os=")).collect();
            let [o, directory] = rest.as_slice() else { return usage() };
            return if *o == "-o" { compile_tests(input, directory, &config) } else { usage() };
        }
    }
    if matches!(raw.as_slice(), [f] if f == "--instrument-capabilities") {
        print!("{}", instrument_capabilities());
        return ExitCode::SUCCESS;
    }
    // Diagnostic-only compiler facts. Never reflect requested lock values as
    // measured capabilities; a separate trusted receipt must bind the binary.
    if raw.iter().any(|a| a == "--venv-compiler-facts-v1") {
        if raw.len() != 1 { return usage(); }
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let result = writeln!(out, "atto-compiler-facts-v1\nbackend=rs\nversion={}\ncompiler_host_arch={}\ncompiler_host_os={}\noutput_family=wasm-and-esm\nsource_commit=unverified\nartifact_sha256=unverified\nruntime_abi=unverified\nmemory_abi=unverified\nmemory_enforcement=unverified\nguest_aot=unverified\nguest_zero_gc=unverified\ncompiler_execution=not-authorized",
            env!("CARGO_PKG_VERSION"), std::env::consts::ARCH, std::env::consts::OS).and_then(|_| out.flush());
        return if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::from(2) };
    }
    if raw.first().is_some_and(|arg| arg == "--verify-bounds-v1") {
        return bounds_command(&raw[1..]);
    }
    if raw.first().is_some_and(|a| a == "--emit-abi" || a == "--emit-interface" || a.starts_with("--emit-header=")) {
        return interface_command(&raw);
    }
    // Separate explicit ABI, no package/import lookup or borrow-report modes.
    if raw.first().is_some_and(|a| a == "--durable-scalar-v1" || a == "--durable-counter-actor-v1") {
        let [_, input, flag, output] = raw.as_slice() else { return usage(); };
        if flag != "-o" { return usage(); }
        let source = match read_diagnostic_source(input) {
            Ok(source) => source,
            Err(e) => { eprintln!("{input}: {e}"); return ExitCode::from(2); }
        };
        let compiled = if raw[0] == "--durable-counter-actor-v1" {
            atto_compiler::durable_counter_actor::compile(&source)
        } else {
            atto_compiler::compile_durable_scalar(&source)
        };
        return match compiled {
            Ok(bytes) => match attoc_publish::publish_artifact(output, &bytes) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => { eprintln!("{output}: {e}"); ExitCode::from(2) }
            },
            Err(d) => { eprintln!("{input}: {d}"); ExitCode::from(1) }
        };
    }
    if raw.first().is_some_and(|s| s == "--scalar-call-footprint-v1") {
        if raw.len()!=4{return usage();}
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        return match atto_compiler::compile_with_scalar_call_footprint(&source,&raw[2],&raw[3]){
            Ok((_,report))=>{use std::io::Write;let mut out=std::io::stdout().lock();
                if writeln!(out,"{report}").and_then(|_|out.flush()).is_err(){ExitCode::from(2)}else{ExitCode::SUCCESS}}
            Err(d)=>{eprintln!("{d}");ExitCode::from(2)}
        };
    }
    if raw.first().is_some_and(|s| s == "--scalar-rewrite-compare-v1") {
        if raw.len() != 5 { return usage(); }
        let read = |path: &str| -> std::io::Result<String> {
            let mut source=String::new();
            std::fs::File::open(path)?.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)?;
            Ok(source)
        };
        let (before,after)=match (read(&raw[1]),read(&raw[2])) {
            (Ok(a),Ok(b))=>(a,b), _=>return ExitCode::from(2)
        };
        return match atto_compiler::compare_scalar_rewrite_v1(&before,&after,&raw[3],&raw[4]) {
            Ok((matched,report))=>{
                use std::io::Write;
                let mut out=std::io::stdout().lock();
                if writeln!(out,"{report}").and_then(|_|out.flush()).is_err(){ExitCode::from(2)}
                else if matched{ExitCode::SUCCESS}else{ExitCode::from(1)}
            }
            Err(d)=>{eprintln!("{d}");ExitCode::from(2)}
        };
    }
    if raw.first().is_some_and(|s| s == "--diagnostics-recheck-v1") {
        if raw.len() != 6 { return usage(); }
        let (Ok(original), Ok(candidate)) = (read_diagnostic_source(&raw[1]), read_diagnostic_source(&raw[2])) else { return ExitCode::from(2); };
        return write_diagnostic_report(atto_compiler::diag::recheck_v1(&original, &candidate, &raw[3], &raw[4], &raw[5]));
    }
    if raw.first().is_some_and(|s| matches!(s.as_str(), "--diagnostics-v1" | "--diagnostics-v2" | "--diagnostics-v3")) {
        if raw.len() != 4 { return usage(); }
        let Ok(source) = read_diagnostic_source(&raw[1]) else { return ExitCode::from(2); };
        let result = if raw[0] == "--diagnostics-v3" { atto_compiler::diag::report_v3(&source, &raw[2], &raw[3]) }
            else if raw[0] == "--diagnostics-v2" { atto_compiler::diag::report_v2(&source, &raw[2], &raw[3]) }
            else { atto_compiler::diag::report_v1(&source, &raw[2], &raw[3]) };
        return write_diagnostic_report(result);
    }
    if raw.first().is_some_and(|s|s=="--sqlite-mutation-guest-v1"){
        let mut disk=false;let mut write=false;let mut i=1;
        while i<raw.len(){
            match raw[i].as_str(){
                "--grant=SQLITE_DISK" if !disk=>disk=true,
                "--grant=FILESYSTEM_WRITE" if !write=>write=true,
                _=>break,
            }
            i+=1;
        }
        if raw.len()!=i+3||raw[i+1]!="-o"||raw[i].starts_with('-')||!raw[i+2].ends_with(".wasm"){return usage();}
        if !std::fs::symlink_metadata(&raw[i]).is_ok_and(|m|m.is_file()){return ExitCode::from(2);}
        let mut source=String::new();
        if std::fs::File::open(&raw[i]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        if source.len()>atto_compiler::SOURCE_CAP{return ExitCode::from(2);}
        return match atto_compiler::sqlite_mutation_guest_v1::compile(&source,disk,write){
            Ok(bytes)=>{
                use std::io::Write;
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&raw[i+2]){
                    Ok(mut f)=>if f.write_all(&bytes).and_then(|_|f.sync_all()).is_ok(){ExitCode::SUCCESS}else{drop(f);let _=std::fs::remove_file(&raw[i+2]);ExitCode::from(2)},
                    Err(e)=>{eprintln!("{e}");ExitCode::from(2)}
                }
            },
            Err(d)=>{eprintln!("{d}");ExitCode::from(1)}
        };
    }
    if raw.first().is_some_and(|s|s=="--diagnostic-format=jsonl"){return json_check(&raw);} 
    if raw.first().is_some_and(|s|s=="--mobile-counter-wasm-v1"){
        if raw.len()!=4||raw[2]!="-o"||raw[1].starts_with('-')||!raw[3].ends_with(".wasm"){return usage();}
        if !std::fs::symlink_metadata(&raw[1]).is_ok_and(|m|m.is_file()){return ExitCode::from(2);}
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        return match atto_compiler::mobile_counter_abi_v1::compile(&source){
            Ok(bytes)=>{
                use std::io::Write;
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&raw[3]){
                    Ok(mut f)=>if f.write_all(&bytes).and_then(|_|f.sync_all()).is_ok(){ExitCode::SUCCESS}else{drop(f);let _=std::fs::remove_file(&raw[3]);ExitCode::from(2)},
                    Err(e)=>{eprintln!("{e}");ExitCode::from(2)}
                }
            },
            Err(d)=>{eprintln!("{d}");ExitCode::from(1)}
        };
    }
    if raw.first().is_some_and(|s|s=="--sequence-heap32-wasm-v1"||s=="--private-scalar-memory-v1"||s=="--growing-array-host-backed-v1"||s=="--host-backed-task-v1"||s=="--typed-overflow-recovery-v1"||s=="--checked-task-wakes-v1"||s=="--hosted-dual-stdio-v1"||s=="--hosted-triple-stdio-v1"||s=="--regex-pattern-v1"||s=="--hosted-stdin-match-v1"||s=="--hosted-stdin-echo-v1"){
        if raw.len()!=4||raw[2]!="-o"||raw[1].starts_with('-')||!raw[3].ends_with(".wasm"){return usage();}
        // Do not open directories, symlinks, or named pipes as source input.
        if !std::fs::symlink_metadata(&raw[1]).is_ok_and(|m|m.is_file()) { return ExitCode::from(2); }
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        if source.len()>atto_compiler::SOURCE_CAP{return ExitCode::from(2);}
        let compiled = match raw[0].as_str() {
            "--hosted-stdin-echo-v1" => atto_compiler::hosted_stdin_match_v1::compile_echo(&source),
            "--regex-pattern-v1" => atto_compiler::regex_pattern_v1::compile(&source),
            "--hosted-stdin-match-v1" => atto_compiler::hosted_stdin_match_v1::compile(&source),
            "--hosted-dual-stdio-v1" => atto_compiler::hosted_dual_stdio_v1::compile(&source),
            "--hosted-triple-stdio-v1" => atto_compiler::hosted_dual_stdio_v1::compile_triple(&source),
            "--typed-overflow-recovery-v1" => atto_compiler::typed_overflow_wasm_v1::compile(&source),
            "--private-scalar-memory-v1" => atto_compiler::compile_private_scalar_memory_v1(&source),
            "--checked-task-wakes-v1" => atto_compiler::compile_checked_task_wakes(&source),
            "--host-backed-task-v1" => atto_compiler::compile_host_backed_task_v1(&source),
            "--growing-array-host-backed-v1" => atto_compiler::compile_growing_array_host_backed_v1(&source),
            _ => atto_compiler::compile_sequence_heap32_v1(&source),
        };
        return match compiled{
            Ok(bytes)=>{
                use std::io::Write;
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&raw[3]){
                    Ok(mut f)=>if f.write_all(&bytes).and_then(|_|f.sync_all()).is_ok(){ExitCode::SUCCESS}else{drop(f);let _=std::fs::remove_file(&raw[3]);ExitCode::from(2)},
                    Err(e)=>{eprintln!("{e}");ExitCode::from(2)}
                }
            },
            Err(d)=>{eprintln!("{d}");ExitCode::from(1)}
        };
    }
    if raw.first().is_some_and(|s|s=="--allocation-census-v1"){
        if raw.len()!=2{return usage();}
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        return match atto_compiler::compile_with_allocation_census(&source){
            Ok((guest,c))=>{
                let sites=c.allocations.iter().map(|a|format!(r#"{{"function":{},"site":{},"bytes":{}}}"#,a.function,a.site,a.bytes)).collect::<Vec<_>>().join(",");
                println!(r#"{{"schema":"atto-typed-allocation-census-v1","source_sha256":"{}","guest_sha256":"{}","scope":"straight-line-normal-completion","heap_enabled":{},"allocated_bytes":{},"occurrences":[{}]}}"#,atto_compiler::sha256::hex_digest(source.as_bytes()),atto_compiler::sha256::hex_digest(&guest),c.heap_enabled,c.bytes,sites);
                ExitCode::SUCCESS
            },
            Err(d)=>{eprintln!("{d}");ExitCode::from(1)}
        };
    }

    if raw.first().is_some_and(|s|s=="--escape-new-seed-v1"){
        if raw.len()!=3||raw[1].starts_with('-'){return usage();}
        if !std::fs::symlink_metadata(&raw[1]).is_ok_and(|m|m.is_file()){return ExitCode::from(2);}
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        return match atto_compiler::escape_new_site_seed::compile_checked_new_receipt(&source,&raw[2]){
            Ok(report)=>{
                use std::io::Write;
                let mut out=std::io::stdout().lock();
                if writeln!(out,"{report}").and_then(|_|out.flush()).is_ok(){ExitCode::SUCCESS}else{ExitCode::from(2)}
            }
            Err(d)=>{eprintln!("{d}");ExitCode::from(1)}
        };
    }

    // Report-only scalar pilot; does not replace --verify=strict.
    if raw.first().is_some_and(|s| s == "--verify-audit-scalar-v1") {
        if raw.len() != 4 { return usage(); }
        let mut bytes = Vec::new();
        let source = match std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP + 1) as u64).read_to_end(&mut bytes)) {
            Ok(_) => match String::from_utf8(bytes) { Ok(s)=>s, Err(_)=>return usage() },
            Err(e)=>{ eprintln!("{e}"); return ExitCode::from(2); }
        };
        return match atto_compiler::compile_with_gradual_scalar_audit(&source, &raw[2], &raw[3]) {
            Ok((_, report))=> {
                use std::io::Write;
                let mut out=std::io::stdout().lock();
                if writeln!(out,"{report}").and_then(|_|out.flush()).is_ok(){ExitCode::SUCCESS}else{ExitCode::from(2)}
            },
            Err(e)=>{eprintln!("{}: {}",e.code,e.message);ExitCode::from(1)}
        };
    }

    if raw.first().is_some_and(|s| s == "--index-cfg-v1") {
        if raw.len() != 3 { return usage(); }
        let mut bytes = Vec::new();
        let source = match std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP + 1) as u64).read_to_end(&mut bytes)) {
            Ok(_) => match String::from_utf8(bytes) { Ok(s)=>s, Err(_)=>return usage() },
            Err(e)=>{ eprintln!("{e}"); return ExitCode::from(2); }
        };
        return match atto_compiler::compile_with_scalar_cfg(&source, &raw[2]) {
            Ok((_, receipt))=> {
                use std::io::Write;
                let mut out=std::io::stdout().lock();
                if writeln!(out,"{receipt}").and_then(|_|out.flush()).is_ok(){ExitCode::SUCCESS}else{ExitCode::from(2)}
            },
            Err(e)=>{eprintln!("{}: {}",e.code,e.message);ExitCode::from(1)}
        };
    }
    let runtime_check_transport = matches!(
        raw.as_slice(),
        [policy, flag, entry]
            if policy == "--permission-check=runtime" && flag == "--check" && !entry.starts_with('-')
    );
    #[cfg(not(target_arch = "wasm32"))]
    if raw.first().is_some_and(|s| s == "--return-clause-report") {
        use std::io::Write;
        if raw.len() != 6 || !raw[1].ends_with(".atto") { return usage(); }
        let input = match std::fs::File::open(&raw[1]) {
            Ok(f) => f,
            Err(e) => { eprintln!("return clause source: {e}"); return ExitCode::from(2); }
        };
        let mut bytes = Vec::new();
        const LIMIT: usize = 64 * 1024;
        if input.take((LIMIT + 1) as u64).read_to_end(&mut bytes).is_err() || bytes.len() > LIMIT {
            eprintln!("return clause source exceeds budget or could not be read");
            return ExitCode::from(2);
        }
        let source = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => { eprintln!("return clause source must be UTF-8"); return ExitCode::from(2); }
        };
        // Identity is caller-declared. This check-only report path never
        // emits executable code or writes a workspace artifact.
        match atto_compiler::index_facts::emit_return_clause_report(
            &source, &raw[2], &raw[3], &raw[4], &raw[5]) {
            Ok(report) => {
                if writeln!(std::io::stdout().lock(), "{report}").is_err() {
                    return ExitCode::from(1);
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => { eprintln!("{e}"); return ExitCode::from(1); }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if raw.first().is_some_and(|s| s == "--index-scopes") {
        let [_, manifest, output] = raw.as_slice() else { return usage(); };
        return match index_scopes(manifest, output) {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => { eprintln!("{reason}"); ExitCode::from(2) }
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    if raw.first().is_some_and(|s| s=="--index-facts") {
        use std::io::Write;
        if raw.len()!=3 || !raw[1].ends_with(".atto") { return usage(); }
        let input=match std::fs::File::open(&raw[1]) {Ok(f)=>f,Err(e)=>{eprintln!("index source: {e}");return ExitCode::from(2);}};
        let mut bytes=Vec::new();
        if input.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_end(&mut bytes).is_err() || bytes.len()>atto_compiler::SOURCE_CAP {return ExitCode::from(2);}
        let source=match String::from_utf8(bytes){Ok(s)=>s,Err(_)=>return ExitCode::from(2)};
        match atto_compiler::index_facts::emit(&source,&raw[2]) {
            Ok(facts)=>{if writeln!(std::io::stdout().lock(),"{facts}").is_err(){return ExitCode::from(1);} return ExitCode::SUCCESS;}
            Err(e)=>{eprintln!("{e}");return ExitCode::from(1);}
        }
    }
    if matches!(raw.as_slice(), [flag, _] if flag == "--select-arms-v1") {
        let mut source = String::new();
        let result = std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source));
        if result.is_err() { eprintln!("E_IO: cannot read bounded UTF-8 source"); return ExitCode::from(2); }
        return match atto_compiler::compile_select_arms_v1(&source) {
            Ok(bytes) => { use std::io::Write; if std::io::stdout().write_all(&bytes).is_ok() { ExitCode::SUCCESS } else { ExitCode::from(2) } },
            Err(d) => { eprintln!("{d}"); ExitCode::from(1) }
        };
    }
    if matches!(raw.as_slice(), [flag, _] if flag == "--counted-ready-v1") {
        let mut source = String::new();
        let result = std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source));
        if result.is_err() { eprintln!("E_IO: cannot read bounded UTF-8 source"); return ExitCode::from(2); }
        return match atto_compiler::compile_counted_ready_v1(&source) {
            Ok(bytes) => { use std::io::Write; if std::io::stdout().write_all(&bytes).is_ok() { ExitCode::SUCCESS } else { ExitCode::from(2) } },
            Err(d) => { eprintln!("{d}"); ExitCode::from(1) }
        };
    }
    let mut args = Vec::new();
    let mut strict = false;
    let mut javascript = false;
    let mut owned_unwind = false;
    let mut coverage = false;
    let mut full_coverage = false;
    let mut coverage_site_getters = false;
    let mut coverage_map: Option<String> = None;
    let mut coverage_git_tree: Option<String> = None;
    let mut static_manifest: Option<String> = None;

    let mut explicit_linkage = false;
    let mut dependency_evidence = false;
    let mut mobile_step = false;
    let mut language_version = None;
    let mut single_source = false;
    let (mut report_path, mut compiler_sha, mut case) = (None, None, None);
    let (mut index_path, mut index_unit): (Option<String>, Option<String>) = (None, None);
    let (mut state_manifest, mut upgrade_from): (Option<String>, Option<String>) = (None, None);
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
        if a == "--coverage=full" || a == "--coverage" {
            if coverage || full_coverage { return usage(); }
            full_coverage = true;
            continue;
        }
        if a == "--coverage-site-getters" {
            if coverage_site_getters { return usage(); }
            coverage_site_getters = true;
            continue;
        }
        if a == "--coverage-map" {
            if coverage_map.is_some() { return usage(); }
            match it.next() { Some(v) => coverage_map = Some(v), None => return usage() }
            continue;
        }
        if a == "--static-manifest-sha256" {
            // AttoIndex workspace manifest (atto_index_coverage_manifest) for
            // multi-unit workspaces; the single-unit default only matches an
            // index that contains exactly this unit.
            if static_manifest.is_some() { return usage(); }
            match it.next() {
                Some(v) if v.len() == 64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
                    static_manifest = Some(v),
                _ => { eprintln!("--static-manifest-sha256 needs 64 lowercase hex digits"); return ExitCode::from(2); }
            }
            continue;
        }
        if a == "--coverage-git-tree" {
            if coverage_git_tree.is_some() { return usage(); }
            match it.next() {
                Some(v) if valid_pr_tree(&v) => coverage_git_tree = Some(v),
                _ => return usage(),
            }
            continue;
        }
        if a == "--language-version" {
            if language_version.is_some() { return usage(); }
            language_version = match it.next().as_deref() {
                Some("1") => Some(atto_compiler::parser::LanguageVersion::Legacy),
                Some("2") => Some(atto_compiler::parser::LanguageVersion::Explicit),
                _ => return usage(),
            };
            single_source = true;
            continue;
        }
        let state_option = a.strip_prefix("--actor-state-manifest=").map(|path| (&mut state_manifest, path))
            .or_else(|| a.strip_prefix("--upgrade-from=").map(|path| (&mut upgrade_from, path)));
        if let Some((slot, path)) = state_option {
            if path.is_empty() || slot.is_some() { return usage(); }
            *slot = Some(path.to_string());
            continue;
        }
        if a == "--mobile-step-v1" {
            if mobile_step { return usage(); }
            mobile_step = true;
            continue;
        }
        if let Some(mode) = a.strip_prefix("--coverage=") {
            if mode != "functions" || coverage || full_coverage {
                eprintln!("E_COVERAGE_UNSUPPORTED: expected exactly one coverage mode");
                return ExitCode::from(2);
            }
            coverage = true;
            continue;
        }
        if a == "--index-dependency-evidence" {
            if dependency_evidence { return usage(); }
            dependency_evidence = true;
            continue;
        }
        if a == "--owned-unwind-v1" {
            if owned_unwind { return usage(); }
            owned_unwind = true;
            continue;
        }
        if a == "--emit=js" {
            if javascript { return usage(); }
            javascript = true;
            continue;
        }
        if a == "--single-source" {
            if single_source { return usage(); }
            single_source = true;
            continue;
        }
        if a == "--verify=strict" {
            if strict { return usage(); }
            strict = true;
            continue;
        }
        if let Some(mode) = a.strip_prefix("--link=") {
            if explicit_linkage {
                eprintln!("E_LINK_MODE: duplicate --link selection");
                return ExitCode::from(2);
            }
            explicit_linkage = true;
            match mode {
                // Existing source linker emits one linked guest Wasm artifact.
                // This is not independently cached object emission or OS static linkage.
                "static" => {},
                "dynamic" | "hybrid" => {
                    eprintln!("E_LINK_MODE_UNSUPPORTED: {mode} package linkage requires a verified separate-module ABI");
                    return ExitCode::from(2);
                }
                _ => {
                    eprintln!("E_LINK_MODE: expected static|dynamic|hybrid");
                    return ExitCode::from(2);
                }
            }
            continue;
        }
        if let Some(os) = a.strip_prefix("--target-os=") {
            // Selects platform-variant library units such as std/path.
            match os {
                "windows" => atto_compiler::library::set_target_os(atto_compiler::library::TargetOs::Windows),
                "linux" | "macos" | "freebsd" | "posix" =>
                    atto_compiler::library::set_target_os(atto_compiler::library::TargetOs::Posix),
                _ => {
                    eprintln!("unknown --target-os (expected linux|macos|freebsd|posix|windows)");
                    return ExitCode::from(2);
                }
            }
            continue;
        }
        let slot = match a.as_str() {
            "--borrow-report" => &mut report_path,
            "--compiler-git-sha" => &mut compiler_sha,
            "--case" => &mut case,
            "--index" => &mut index_path,
            "--index-unit" => &mut index_unit,
            _ => { args.push(a); continue; }
        };
        if matches!(a.as_str(), "--index" | "--index-unit") && slot.is_some() { return usage(); }
        match it.next() {
            Some(v) => *slot = Some(v),
            None => return usage(),
        }
    }
    if coverage_site_getters && !full_coverage {
        eprintln!("--coverage-site-getters requires --coverage=full");
        return ExitCode::from(2);
    }
    if coverage_git_tree.is_some() && (!full_coverage || coverage_map.is_none() || index_path.is_none()
        || !index_unit.as_deref().is_some_and(valid_pr_unit)) {
        eprintln!("--coverage-git-tree requires coverage, map, index and canonical logical --index-unit");
        return ExitCode::from(2);
    }
    if mobile_step && (coverage || full_coverage || owned_unwind || javascript || strict || report_path.is_some() || compiler_sha.is_some() || case.is_some() || index_path.is_some() || index_unit.is_some()) { return usage(); }
    if (coverage || full_coverage) && (owned_unwind || javascript || strict || report_path.is_some()) {
        eprintln!("coverage cannot be combined with alternate emitters or borrow reports");
        return ExitCode::from(2);
    }
    if owned_unwind && (javascript || strict || report_path.is_some() || compiler_sha.is_some() || case.is_some()) { return usage(); }
    if javascript && (strict || report_path.is_some() || compiler_sha.is_some() || case.is_some()) {
        eprintln!("JavaScript output is single-source only and cannot be combined with strict or borrow reports");
        return ExitCode::from(2);
    }
    if single_source && (strict || javascript || coverage || owned_unwind || mobile_step) { return usage(); }
    if strict && (report_path.is_some() || compiler_sha.is_some() || case.is_some()) {
        eprintln!("strict verification cannot be combined with borrow reports");
        return ExitCode::from(2);
    }
    if index_path.is_some() {
        if report_path.is_some() || owned_unwind || javascript || strict {
            eprintln!("--index cannot be combined with borrow reports, --emit=js, --verify=strict or --owned-unwind-v1");
            return ExitCode::from(2);
        }
        atto_compiler::index_export::begin();
    } else if full_coverage {
        // Every coverage map is checked against the static inventory, so an
        // unprobed statement fails the build even when no index is written.
        atto_compiler::index_export::begin();
    } else if index_unit.is_some() {
        return usage();
    }
    if report_path.is_some() {
        let sha_ok = compiler_sha.as_deref().is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if !sha_ok {
            eprintln!("--borrow-report requires --compiler-git-sha <40 hex>");
            return ExitCode::from(2);
        }
        atto_compiler::borrow_export::begin();
    } else if (compiler_sha.is_some() && index_path.is_none()) || case.is_some() {
        return usage();
    }
    let mut report_source: Option<Vec<u8>> = None;
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("usage: attoc --durable-scalar-v1 <input.atto> -o out.wasm\n       attoc --scalar-rewrite-compare-v1 BEFORE AFTER UNIT COMPILER_GIT_SHA\n       attoc --scalar-call-footprint-v1 FILE UNIT COMPILER_GIT_SHA\n       attoc --verify-bounds-v1 report|require FILE CALLABLE [-o out.wasm]\n       attoc --durable-counter-actor-v1 <input.atto> -o out.wasm\n       attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions|--coverage=full|--typed-overflow-recovery-v1] <input.atto> [-o out.wasm] [--link=static]\n       attoc --regex-pattern-v1 <input.atto> -o out.wasm\n       attoc --checked-task-wakes-v1 <input.atto> -o out.wasm\n       attoc --check <input.atto> [--index OUT --index-unit UNIT [--compiler-git-sha SHA]]\n       attoc --index-scopes MANIFEST OUT\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]");
        return ExitCode::SUCCESS;
    }
    let (input, output) = match args.as_slice() {
        // The public atto launcher always supplies the default runtime-only
        // policy. This exact check-only transport cannot execute a guest or
        // grant permissions. Other policy modes, scope flags, duplicates and
        // artifact-producing invocations remain unsupported (usage status 2).
        [_, _, entry] if runtime_check_transport => (Input::Check(entry.clone()), None),
        [flag, entry] if flag == "--check" => (Input::Check(entry.clone()), None),
        [i] if !i.starts_with('-') => (Input::Single(i.clone()), None),
        [i, o, out] if !i.starts_with('-') && o == "-o" => (Input::Single(i.clone()), Some(out.clone())),
        [flag, entry] if flag == "--package" => (Input::Discovered(entry.clone()), None),
        [flag, entry, o, out] if flag == "--package" && o == "-o" =>
            (Input::Discovered(entry.clone()), Some(out.clone())),
        [p, root, e, entry] if p == "--package-root" && e == "--entry" =>
            (Input::Package { root: root.clone(), entry: entry.clone() }, None),
        [p, root, e, entry, o, out]
            if p == "--package-root" && e == "--entry" && o == "-o" =>
            (Input::Package { root: root.clone(), entry: entry.clone() }, Some(out.clone())),
        [p, root, e, entry, flag, digest]
            if p == "--package-root" && e == "--entry" && flag == "--trusted-lock-sha256" =>
            (Input::LockedPackage { root: root.clone(), entry: entry.clone(), digest: digest.clone() }, None),
        [p, root, e, entry, flag, digest, o, out]
            if p == "--package-root" && e == "--entry" && flag == "--trusted-lock-sha256" && o == "-o" =>
            (Input::LockedPackage { root: root.clone(), entry: entry.clone(), digest: digest.clone() }, Some(out.clone())),
        _ => return usage(),
    };
    if dependency_evidence && (index_path.is_none() || !matches!(&input, Input::Check(_))) {
        eprintln!("--index-dependency-evidence requires --check SOURCE --index NEW_FILE");
        return ExitCode::from(2);
    }
    if index_path.is_some() && !dependency_evidence && matches!(&input, Input::Check(_)) {
        atto_compiler::index_export::begin_check_only();
    }
    if mobile_step && !matches!(&input, Input::Single(_)) { return usage(); }
    if coverage && !matches!(&input, Input::Single(_)) { return usage(); }
    if owned_unwind && !matches!(&input, Input::Single(_)) { return usage(); }
    if javascript && !matches!(&input, Input::Single(_)) { return usage(); }
    if strict && !matches!(&input, Input::Single(_) | Input::Check(_)) {
        eprintln!("strict verification currently supports only single-source inputs");
        return ExitCode::from(2);
    }
    if index_path.is_some() && !matches!(&input, Input::Single(_) | Input::Check(_)) { return usage(); }
    if index_path.is_some() {
        let source_path = match &input {
            Input::Single(p) | Input::Check(p) => p.as_str(),
            _ => return usage(),
        };
        if !atto_compiler::valid_index_unit(index_unit.as_deref().unwrap_or(source_path)) {
            eprintln!("E_INDEX_UNIT_ID: expected canonical workspace-relative unit path; no facts published");
            return ExitCode::from(2);
        }
    }
    let actor_upgrade = state_manifest.is_some() || upgrade_from.is_some();
    // Read the old manifest before compiling: it may be the file to be replaced.
    let previous = match &upgrade_from {
        None => Vec::new(),
        Some(path) => match read_state_manifest(path) {
            Ok(actors) => actors,
            Err(reason) => { eprintln!("{path}: {reason}"); return ExitCode::from(1); }
        },
    };
    if let Some(manifest) = &state_manifest {
        let sources = match &input {
            Input::Single(p) | Input::Check(p) | Input::Discovered(p) => vec![PathBuf::from(p)],
            Input::Package { root, entry } | Input::LockedPackage { root, entry, .. } => vec![Path::new(root).join(entry)],
        };
        if sources.iter().map(PathBuf::as_path).chain(output.as_deref().map(Path::new)).any(|p| same_file(p, Path::new(manifest))) {
            eprintln!("{manifest}: the actor state manifest must not replace the source or the output");
            return ExitCode::from(2);
        }
    }
    if actor_upgrade { atto_compiler::actor_state_manifest_v1::begin(); }
    let cov_source_path = match &input { Input::Single(p) => Some(p.clone()), _ => None };
    if full_coverage || coverage_map.is_some() {
        if !full_coverage || coverage_map.is_none() || cov_source_path.is_none() || javascript || strict
            || owned_unwind || actor_upgrade || report_path.is_some() {
            eprintln!("E_COVERAGE_UNSUPPORTED: --coverage=full requires --coverage-map MAP.json and a single-source Wasm compile \
                       (not --check, --package, --emit=js, --verify=strict, --owned-unwind-v1, actor hot-upgrade manifests or borrow reports)");
            return ExitCode::from(2);
        }
        let unit = index_unit.clone().or_else(|| cov_source_path.clone()).unwrap_or_default();
        // A combined index/map must use an admissible logical identity before
        // any sidecar is written. Absolute source filenames are not unit keys.
        if index_path.is_some() && !valid_pr_unit(&unit) {
            eprintln!("combined coverage and index require a canonical relative --index-unit");
            return ExitCode::from(2);
        }
        // Reject identical output paths before writing any sidecar. This is
        // lexical path checking, not a claim of filesystem alias resolution.
        let mut paths = std::collections::BTreeSet::new();
        for p in [cov_source_path.as_deref(), output.as_deref(), coverage_map.as_deref(), index_path.as_deref()].into_iter().flatten() {
            if !paths.insert(Path::new(p)) {
                eprintln!("coverage input/output paths must be distinct"); return ExitCode::from(2);
            }
        }
        atto_compiler::coverage_export::begin_with_site_getters(&unit, coverage_site_getters);
    }
    if static_manifest.is_some() && !full_coverage {
        eprintln!("--static-manifest-sha256 only applies to --coverage=full builds");
        return ExitCode::from(2);
    }
    let mut external_index_dependency = false;
    // The files a checked, indexed source imports, and its own logical path.
    let mut index_links: Option<(atto_compiler::index_link::Links, PathBuf)> = None;
    // Set when a single source compiled without a manifest, so its root was
    // only the file's own directory: path errors then get a migration hint.
    let mut no_manifest_root = false;
    if single_source && !matches!(&input, Input::Single(_) | Input::Check(_)) {
        eprintln!("--single-source cannot be combined with package linking");
        return ExitCode::from(2);
    }
    let check_only = matches!(&input, Input::Check(_));
    let (label, mut compiled) = match input {
        Input::Single(path) | Input::Check(path) => {
            let source = match std::fs::read(&path).map(String::from_utf8) {
                Ok(Ok(s)) => s,
                _ => {
                    eprintln!("{path}: cannot read UTF-8 source");
                    return ExitCode::from(2);
                }
            };
            if report_path.is_some() || index_path.is_some() || full_coverage { report_source = Some(source.as_bytes().to_vec()); }
            if full_coverage {
                let logical = index_unit.as_deref().unwrap_or(&path);
                let result = atto_compiler::compile_full_coverage(&source, Path::new(logical));
                (path, result)
            } else if mobile_step {
                (path, atto_compiler::mobile_step_v1::compile(&source))
            } else if coverage {
                (path, atto_compiler::compile_function_coverage(&source))
            } else if owned_unwind {
                (path, atto_compiler::compile_owned_unwind_v1(&source))
            } else if javascript {
                (path, atto_compiler::compile_js(&source).map(String::into_bytes))
            } else if strict {
                (path, atto_compiler::compile_verified_strict(&source))
            } else if let Some(version) = language_version {
                (path, atto_compiler::compile_with_version(&source, version))
            } else if single_source {
                // Same closed-source entry as the browser compiler. No filesystem
                // import resolver, no downgrade after linked-source denial.
                (path, if let Some(result) = closed_regex(&source) { result }
                    else { atto_compiler::compile(&source) })
            } else {
            // A root-relative logical path enables use default namespace(N)
            // without leaking the host's absolute directory into symbol IDs.
            // The root comes from the file and its manifest, not the cwd, so
            // the result is the same whichever directory attoc runs from.
            // A source with no `import` at all is a closed unit: compile it the
            // same way wherever it lives, still passing its root-relative path
            // for `use default namespace`. Anything that imports takes the
            // checked file linker, with every one of its gates unchanged.
            let closed = atto_compiler::lexer::scan(&source).is_ok_and(|tokens| !tokens.iter()
                .any(|t| matches!(&t.tok, atto_compiler::lexer::Tok::Ident(s) if s == "import")));
            let result = match source_root(Path::new(&path)) {
                Err(diagnostic) => Err(diagnostic),
                Ok(found) => {
                    no_manifest_root = !found.manifest;
                    let (root, name) = (found.root, found.logical);
                    // Without a manifest there is no package root to start from.
                    let no_root = || "an import that starts with '+' needs a package root: no .atto.pkg.toml was found in or above this folder";
                    let rooted = |text: &str| if no_manifest_root { atto_compiler::project_root_import::first(text) } else { None };
                    let read_import = |root: &Path, path: &Path| {
                        let text = read_import(root, path)?;
                        if rooted(&text).is_some() {
                            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, no_root()));
                        }
                        Ok::<_, std::io::Error>(text)
                    };
                    if let Some(pos) = rooted(&source) { Err(atto_compiler::Diagnostic::new(pos, "E_IMPORT_PATH", no_root())) }
                    else if let Some(result) = closed_regex(&source) { result }
                    else if closed { atto_compiler::compile_with_path(&source, name.as_path()) }
                    else if check_only && index_path.is_some() && !dependency_evidence {
                        // Nothing is emitted here, so the facts may describe one
                        // file of a linked program as long as they name the rest.
                        // Without a manifest, the unit key says where the tree
                        // starts, so `../` can reach the rest of it.
                        let (root, name) = if found.manifest { (root, name) } else {
                            index_unit.as_deref().and_then(|unit| unit_root(&root.join(&name), Path::new(unit)))
                                .unwrap_or((root, name))
                        };
                        let (result, links) = atto_compiler::index_link::compile(&source, &name, |path| read_import(&root, path));
                        index_links = Some((links, name));
                        result
                    }
                    else { atto_compiler::compile_with_imports(&source, name.as_path(), |path| {
                        // Do not publish root-only freshness for a linked input.
                        if index_path.is_some() {
                            external_index_dependency = true;
                            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
                                "index v1 requires a closed source unit; linked dependency facts unsupported"));
                        }
                        read_import(&root, path)
                    }) }
                }
            };
            (path, result)
            }
        }
        Input::Discovered(path) => {
            let label = path.clone();
            let mut warnings = Vec::new();
            let result = atto_compiler::package_resolver::compile_discovered_with_warnings(Path::new(&path), &mut warnings);
            for line in warnings { eprintln!("{line}"); }
            (label, result)
        }
        Input::Package { root, entry } => {
            let label = format!("{root}/{entry}");
            let mut warnings = Vec::new();
            let result = atto_compiler::package_resolver::compile_package_with_warnings(Path::new(&root), &entry, &mut warnings);
            for line in warnings { eprintln!("{line}"); }
            (label, result)
        }
        Input::LockedPackage { root, entry, digest } => {
            let label = format!("{root}/{entry}");
            (label, atto_compiler::package_resolver::compile_package_locked(
                Path::new(&root), &entry, &digest))
        }
    };
    let mut index_records = None;
    if let Some(out) = &index_path {
        if external_index_dependency {
            eprintln!("E_INDEX_DEPENDENCY_UNVERIFIED: linked unit requires dependency manifest; no facts published");
            return ExitCode::from(2);
        }
        let Some(source) = &report_source else {
            eprintln!("--index supports single-source compiles only");
            return ExitCode::from(2);
        };
        let library = atto_compiler::index_export::is_library();
        let mut records = atto_compiler::index_export::finish();
        let digest = atto_compiler::sha256::hex_digest(source);
        let text = String::from_utf8_lossy(source);
        let unit = index_unit.clone().unwrap_or_else(|| label.clone());
        let mut dependencies = Vec::new();
        if check_only && !dependency_evidence {
            let lines = text.lines().count();
            let (links, logical) = index_links.take().unwrap_or_default();
            // Imported files are named relative to the same place as this one.
            let base = atto_compiler::index_link::slashed(&logical)
                .and_then(|logical| unit.strip_suffix(logical.as_str()))
                .filter(|base| base.is_empty() || base.ends_with('/'));
            let name = |path: &Path| atto_compiler::index_link::slashed(path).unwrap_or_default();
            match base {
                Some(base) => {
                    let key = |path: &Path| format!("{base}{}", name(path));
                    compiled = compiled.map_err(|d| links.attribute(&records, lines, d));
                    records = links.own_records(records, lines, &key);
                    dependencies = links.dependencies.iter().map(|(path, sha256)| (key(path), sha256.clone())).collect();
                }
                None if links.dependencies.is_empty() => records = links.own_records(records, lines, &name),
                None => compiled = Err(root_error("E_INDEX_DEPENDENCY_UNVERIFIED",
                    format!("--index-unit must end with {} to name the files it imports", logical.display()))),
            }
        }
        let ctx = atto_compiler::index_export::FactsContext {
            unit: &unit,
            source: &text,
            source_sha256: &digest,
            compiler: "atto-source.rs",
            compiler_version: env!("CARGO_PKG_VERSION"),
            compiler_git_sha: compiler_sha.as_deref(),
            rejected: compiled.as_ref().err(),
            library,
        };
        // A rejected compilation has no publishable checked unit. Preserve
        // the diagnostic header, but keep provisional function prefixes out
        // of the cross-backend CLI evidence stream.
        let published = if compiled.is_ok() { records.as_slice() } else { &[] };
        if dependency_evidence {
            use std::io::Write;
            let bundle=match atto_compiler::index_export::dependency_evidence(published,&ctx) {
                Ok(bundle)=>bundle,
                Err(reason)=>{
                    eprintln!("E_INDEX_DEPENDENCY_EVIDENCE: {reason}");
                    return ExitCode::from(1);
                }
            };
            let write=std::fs::OpenOptions::new().write(true).create_new(true).open(out)
                .and_then(|mut file|file.write_all(bundle.as_bytes()));
            if write.is_err() {
                eprintln!("{out}: cannot create dependency evidence bundle");
                return ExitCode::from(2);
            }
        } else if std::fs::write(out, atto_compiler::index_export::linked_facts_lines(published, &ctx, &dependencies)).is_err() {
            eprintln!("{out}: cannot write index facts");
            return ExitCode::from(2);
        }
        index_records = Some(records);
    }
    let coverage_inventory = (full_coverage && index_records.is_none()).then(atto_compiler::index_export::finish);
    if let (Some(map_path), Ok(bytes), Some(source)) = (&coverage_map, &compiled, &report_source) {
        let (unit, sites) = atto_compiler::coverage_export::finish();
        if sites.is_empty() {
            eprintln!("{map_path}: program has no coverage sites (nothing to instrument)");
            return ExitCode::from(2);
        }
        let hex = |b: &[u8]| atto_compiler::sha256::hex_digest(b);
        let compiler_bytes = match std::env::current_exe().and_then(std::fs::read) {
            Ok(bytes) if !bytes.is_empty() => bytes,
            _ => { eprintln!("cannot bind coverage to compiler executable"); return ExitCode::from(2); }
        };
        // Distinct evidence configuration: never reuse a legacy map for getters.
        let config = if coverage_site_getters {
            "atto-coverage-config-v1;mode=full;backend=atto-source.rs;target=wasm32-browser-guest;site-keys=checked-ordinal-v1;counter-abi=site-getters-v1"
        } else {
            "atto-coverage-config-v1;mode=full;backend=atto-source.rs;target=wasm32-browser-guest;site-keys=checked-ordinal-v1"
        };
        // In standalone mode retain the explicitly namespaced source-file digest.
        // In PR mode retain the caller-declared Git tree; the single-unit static
        // manifest still binds the exact compiled source bytes. No attestation.
        let source_tree = coverage_git_tree.clone().unwrap_or_else(|| format!("sha256:{}", hex(source)));
        let artifact = hex(bytes);
        let compiler_digest = hex(&compiler_bytes);
        let config_digest = hex(config.as_bytes());
        let inventory = index_records.as_ref().or(coverage_inventory.as_ref()).map_or(&[][..], Vec::as_slice);
        if let Err(reason) = atto_compiler::coverage_export::verify_index_sites(&unit, &sites, inventory) {
            eprintln!("coverage/index identity mismatch: {reason}");
            return ExitCode::from(2);
        }
        let manifest = if index_records.is_some() {
            if let Some(m) = static_manifest.clone() { Some(m) } else {
            match atto_compiler::coverage_export::single_unit_manifest_sha256(
                &unit, &hex(source), env!("CARGO_PKG_VERSION"), compiler_sha.as_deref()) {
                Some(digest) => Some(digest),
                None => { eprintln!("invalid single-unit index manifest identity"); return ExitCode::from(2); }
            }
            }
        } else { static_manifest.clone() };
        let ctx = atto_compiler::coverage_export::MapContext {
            source_tree: &source_tree, artifact_sha256: &artifact, compiler_sha256: &compiler_digest,
            config_sha256: &config_digest, static_manifest_sha256: manifest.as_deref(),
            target: "wasm32-browser-guest",
        };
        if std::fs::write(map_path, atto_compiler::coverage_export::map_json(&unit, &sites, &ctx)).is_err() {
            eprintln!("{map_path}: cannot write coverage map");
            return ExitCode::from(2);
        }
    }
    if let Some(out) = &report_path {
        let mut records = atto_compiler::borrow_export::finish();
        if let Err(d) = &compiled {
            if !records.iter().any(|r| r.local.is_some()) {
                records.push(atto_compiler::borrow_export::Record {
                    function: "<module>".to_string(),
                    local: Some((d.code.to_string(), d.message.clone())),
                    mir: Err("rejected before per-function ownership analysis".to_string()),
                    prefix_at_error: false,
                    origin: None,
                });
            }
        }
        // Package MIR carries its own original source identity. Only single
        // source mode supplies a digest to use for rows without an origin.
        let digest = report_source.as_ref().map_or_else(String::new, |source| {
            atto_compiler::sha256::hex_digest(source)
        });
        let ctx = atto_compiler::borrow_export::ReportContext {
            compiler_git_sha: compiler_sha.as_deref().unwrap_or_default(),
            source_sha256: &digest,
            source_path: &label,
            case: case.as_deref(),
        };
        if std::fs::write(out, atto_compiler::borrow_export::report_lines(&records, &ctx)).is_err() {
            eprintln!("{out}: cannot write borrow report");
            return ExitCode::from(2);
        }
    }
    match compiled {
        Ok(bytes) => {
            let mut manifest = None;
            if actor_upgrade {
                use atto_compiler::actor_state_manifest_v1 as state;
                let refused = match state::finish(&bytes) {
                    Ok(actors) => {
                        manifest = Some(state::render(&actors));
                        state::refusals(&previous, &actors)
                    }
                    Err(reason) => vec![reason],
                };
                if !refused.is_empty() {
                    for reason in refused { eprintln!("{label}: {reason}"); }
                    return ExitCode::from(1);
                }
            }
            let write_manifest = || match (&state_manifest, &manifest) {
                (Some(path), Some(text)) if std::fs::write(path, text).is_err() => {
                    eprintln!("{path}: cannot write actor state manifest");
                    ExitCode::from(2)
                }
                _ => ExitCode::SUCCESS,
            };
            if check_only { return write_manifest(); }
            if let Some(output) = output {
                let published = if javascript {
                    attoc_publish::publish_js(&output, &bytes)
                } else {
                    attoc_publish::publish_artifact(&output, &bytes)
                };
                if let Err(error) = published {
                    eprintln!("{output}: E_ARTIFACT_PUBLICATION: {error}");
                    return ExitCode::from(2);
                }
            } else {
                use std::io::Write;
                if std::io::stdout().write_all(&bytes).is_err() {
                    eprintln!("cannot write compiled Wasm to stdout");
                    return ExitCode::from(2);
                }
            }
            write_manifest()
        }
        Err(d) => {
            eprintln!("{}: {d}", error_place(&label, &d));
            // Only where a manifest would help: an import leaving the file's
            // directory, or a namespace that needs folders above the file.
            let root_bound = (d.code == "E_IMPORT_PATH" && d.message.contains("escapes project root"))
                || d.code == "E_NAMESPACE_DEPTH";
            if no_manifest_root && root_bound {
                eprintln!("hint: no .atto.pkg.toml was found in or above the directory of {label}, so that \
                    directory is its project root; add a .atto.pkg.toml at the project root to import from or \
                    name folders above it");
            }
            ExitCode::from(1)
        }
    }
}

/// atto.tool-hooks.v1 capability manifest (atto-common-source
/// docs/TOOL_HOOKS_V1.md §7). Every hook this backend does not generate is
/// declared `unsupported` (invariant I8). Validate with
/// `attoc --instrument-capabilities | atto-hooks-conform capabilities -`.
fn instrument_capabilities() -> String {
    // Hooks emitted for every tool that consumes them.
    const SUPPORTED: &[&str] = &[
        "fn.enter", "stmt", "branch.arm", "branch.else_implicit", "call",
        "error.throw", "error.raise",
    ];
    // Counted by coverage under synthetic keys; the index has no entity for
    // them. Exact counts: tests/coverage_error_hooks_guest.rs.
    const COVERAGE_ONLY: &[&str] = &["error.catch", "error.recover", "cleanup.defer", "cleanup.finally"];
    // Coverage counts receive bodies by function and statement, with no probe
    // specific to spawn, send or receive.
    const INDEX_ONLY: &[&str] = &["actor.spawn", "actor.send", "actor.receive"];
    const UNSUPPORTED: &[&str] = &[
        "fn.exit.normal", "fn.exit.throw", "fn.exit.raise", "fn.exit.panic", "fn.exit.cancel",
        "alloc", "free", "actor.exit", "actor.restart", "task.suspend", "task.resume",
        "boundary.http", "boundary.tcp", "boundary.file", "boundary.db",
    ];
    let hooks: Vec<String> = SUPPORTED.iter().map(|h| format!("    \"{h}\": \"supported\""))
        .chain(INDEX_ONLY.iter().map(|h| format!("    \"{h}\": {{\"index\": \"supported\", \"coverage\": \"unsupported\", \"*\": \"unsupported\"}}")))
        .chain(COVERAGE_ONLY.iter().map(|h| format!("    \"{h}\": {{\"coverage\": \"supported\", \"*\": \"unsupported\"}}")))
        .chain(UNSUPPORTED.iter().map(|h| format!("    \"{h}\": \"unsupported\"")))
        .collect();
    format!(
        "{{\n  \"schema\": \"atto.tool-hooks.capabilities.v1\",\n  \"backend\": \"atto-source.rs\",\n  \"compiler_version\": \"{}\",\n  \"contract\": \"atto.tool-hooks.v1\",\n  \"scope\": \"wasm32 browser guest; coverage instruments synchronous programs, including strings, heap values, host imports and throw/raise/trap/catch/defer/recover/finally; actor programs have one counter set per actor instance, which the host adds up; programs with generators or tasks, JavaScript output and specialized emitters fail closed with E_COVERAGE_UNSUPPORTED\",\n  \"flags\": {{\"index\": \"--index OUT.jsonl\", \"coverage\": \"--coverage=full --coverage-map MAP.json [--static-manifest-sha256 HEX]\"}},\n  \"tools\": {{\n    \"index\": {{\"modes\": [\"aot\"], \"level\": \"L2\"}},\n    \"coverage\": {{\"modes\": [\"aot\"], \"level\": \"L2\"}},\n    \"profiler\": {{\"modes\": [], \"level\": \"L0\"}},\n    \"debugger\": {{\"modes\": [], \"level\": \"L0\"}},\n    \"tracer\": {{\"modes\": [], \"level\": \"L0\"}}\n  }},\n  \"hooks\": {{\n{}\n  }}\n}}\n",
        env!("CARGO_PKG_VERSION"), hooks.join(",\n"))
}

#[cfg(test)]
mod pr_coverage_identity_tests {
    use super::*;
    #[test]
    fn git_oid_and_single_source_digest_are_distinct() {
        assert!(valid_pr_tree(&"a".repeat(40)));
        assert!(valid_pr_tree(&"b".repeat(64)));
        assert!(!valid_pr_tree(&format!("sha256:{}", "b".repeat(64))));
        assert!(!valid_pr_tree(&"A".repeat(40)));
        assert!(!valid_pr_tree(&"0".repeat(40)));
        assert!(!valid_pr_tree("HEAD"));
    }
    #[test]
    fn canonical_unit_paths_only() {
        assert!(valid_pr_unit("src/é.atto"));
        for path in ["", "/src/a.atto", "src//a.atto", "./a.atto", "src/../a.atto",
                     "C:/a.atto", "src\\a.atto", "a.txt", "a\n.atto"] {
            assert!(!valid_pr_unit(path), "{path:?}");
        }
    }
}
