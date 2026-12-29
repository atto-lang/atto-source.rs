//! Native CLI for browser-guest Wasm compilation.
//! Standalone (no filesystem linking): attoc --single-source input.atto [-o out.wasm]
//! Relative-file linking: attoc input.atto [-o out.wasm]
//!   The project root for ./, ../ imports and `use default namespace` is the
//!   directory of the nearest .atto.pkg.toml above input.atto (or, with none,
//!   input.atto's own directory). The working directory only resolves a
//!   relative input path; it is never used as the project root.
//! Syntax check: attoc --check input.atto
//! Linked package: attoc --package-root DIR --entry src/main.atto [-o out.wasm]
//! Discovered package: attoc --package path/to/main.atto [-o out.wasm]
//! Borrow conformance (single source only), extra flags:
//!   --borrow-report OUT.jsonl --compiler-git-sha <40 hex> [--case ID]
//!   writes atto-borrow-backend-report-v1 lines for atto-borrow-conform cross-check.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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

enum Input {
    Single(String),
    Check(String),
    Discovered(String),
    Package { root: String, entry: String },
    LockedPackage { root: String, entry: String, digest: String },
}

fn usage() -> ExitCode {
    eprintln!("usage: attoc [--verify=strict | --single-source] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto --trusted-lock-sha256 DIGEST [-o out.wasm]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut args = Vec::new();
    let mut strict = false;
    let mut single_source = false;
    let (mut report_path, mut compiler_sha, mut case) = (None, None, None);
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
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
            _ => { args.push(a); continue; }
        };
        match it.next() {
            Some(v) => *slot = Some(v),
            None => return usage(),
        }
    }
    if single_source && strict { return usage(); }
    if strict && (report_path.is_some() || compiler_sha.is_some() || case.is_some()) {
        eprintln!("strict verification cannot be combined with borrow reports");
        return ExitCode::from(2);
    }
    if report_path.is_some() {
        let sha_ok = compiler_sha.as_deref().is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if !sha_ok {
            eprintln!("--borrow-report requires --compiler-git-sha <40 hex>");
            return ExitCode::from(2);
        }
        atto_compiler::borrow_export::begin();
    } else if compiler_sha.is_some() || case.is_some() {
        return usage();
    }
    let mut report_source: Option<Vec<u8>> = None;
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("usage: attoc [--verify=strict | --single-source] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]");
        return ExitCode::SUCCESS;
    }
    let (input, output) = match args.as_slice() {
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
    if strict && !matches!(&input, Input::Single(_) | Input::Check(_)) {
        eprintln!("strict verification currently supports only single-source inputs");
        return ExitCode::from(2);
    }
    if single_source && !matches!(&input, Input::Single(_) | Input::Check(_)) {
        eprintln!("--single-source cannot be combined with package linking");
        return ExitCode::from(2);
    }
    // Set when a single source compiled without a manifest, so its root was
    // only the file's own directory: path errors then get a migration hint.
    let mut no_manifest_root = false;
    let check_only = matches!(&input, Input::Check(_));
    let (label, compiled) = match input {
        Input::Single(path) | Input::Check(path) => {
            let source = match std::fs::read(&path).map(String::from_utf8) {
                Ok(Ok(s)) => s,
                _ => {
                    eprintln!("{path}: cannot read UTF-8 source");
                    return ExitCode::from(2);
                }
            };
            if report_path.is_some() { report_source = Some(source.as_bytes().to_vec()); }
            if strict {
                (path, atto_compiler::compile_verified_strict(&source))
            } else if single_source {
                // Same closed-source entry as the browser compiler. No filesystem
                // import resolver, no downgrade after linked-source denial.
                (path, atto_compiler::compile(&source))
            } else {
            // A root-relative logical path enables use default namespace(N)
            // without leaking the host's absolute directory into symbol IDs.
            // The root comes from the file and its manifest, not the cwd, so
            // the result is the same whichever directory attoc runs from.
            // A source with no `import` at all is a closed unit: compile it the
            // same way wherever it lives, still passing its root-relative path
            // for `use default namespace`. Anything that imports takes the
            // checked file linker, with every one of its gates unchanged.
            let closed = atto_compiler::lexer::lex(&source).is_ok_and(|tokens| !tokens.iter()
                .any(|t| matches!(&t.tok, atto_compiler::lexer::Tok::Ident(s) if s == "import")));
            let result = match source_root(Path::new(&path)) {
                Err(diagnostic) => Err(diagnostic),
                Ok(found) => {
                    no_manifest_root = !found.manifest;
                    let (root, name) = (found.root, found.logical);
                    if closed { atto_compiler::compile_with_path(&source, name.as_path()) }
                    else { atto_compiler::compile_with_imports(&source, name.as_path(), |path| {
                        // Restrict file imports to canonical paths inside this project root.
                        let resolved = root.join(path).canonicalize()?;
                        if !resolved.starts_with(&root) {
                            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,
                                "import resolves outside project root"));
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
                    }) }
                }
            };
            (path, result)
            }
        }
        Input::Discovered(path) => {
            let label = path.clone();
            (label, atto_compiler::package_resolver::compile_discovered(Path::new(&path)))
        }
        Input::Package { root, entry } => {
            let label = format!("{root}/{entry}");
            (label, atto_compiler::package_resolver::compile_package(Path::new(&root), &entry))
        }
        Input::LockedPackage { root, entry, digest } => {
            let label = format!("{root}/{entry}");
            (label, atto_compiler::package_resolver::compile_package_locked(
                Path::new(&root), &entry, &digest))
        }
    };
    if let Some(out) = &report_path {
        let mut records = atto_compiler::borrow_export::finish();
        if let Err(d) = &compiled {
            if !records.iter().any(|r| r.local.is_some()) {
                records.push(atto_compiler::borrow_export::Record {
                    function: "<module>".to_string(),
                    origin: None, // file-level rejection, before any function is linked
                    local: Some((d.code.to_string(), d.message.clone())),
                    mir: Err("rejected before per-function ownership analysis".to_string()),
                    prefix_at_error: false,
                });
            }
        }
        // Linked MIR carries per-unit digests. Only single-source mode has a fallback.
        let digest = report_source.as_deref().map(atto_compiler::sha256::hex_digest).unwrap_or_default();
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
            if check_only { return ExitCode::SUCCESS; }
            if let Some(output) = output {
                if std::fs::write(&output, &bytes).is_err() {
                    eprintln!("{output}: cannot write Wasm output");
                    return ExitCode::from(2);
                }
            } else {
                use std::io::Write;
                if std::io::stdout().write_all(&bytes).is_err() {
                    eprintln!("cannot write compiled Wasm to stdout");
                    return ExitCode::from(2);
                }
            }
            ExitCode::SUCCESS
        }
        Err(d) => {
            eprintln!("{label}: {d}");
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
