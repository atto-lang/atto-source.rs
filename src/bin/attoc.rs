//! Native CLI for browser-guest Wasm compilation.
//! Single source: attoc input.atto [-o out.wasm]
//! Report-only bounded scalar arithmetic: attoc --verify-audit-scalar-v1 FILE UNIT CALLABLE
//! Syntax check: attoc --check input.atto
//! Linked package: attoc --package-root DIR --entry src/main.atto [-o out.wasm]
//! Discovered package: attoc --package path/to/main.atto [-o out.wasm]
//! Borrow conformance (single source only), extra flags:
//!   --borrow-report OUT.jsonl --compiler-git-sha <40 hex> [--case ID]
//!   writes atto-borrow-backend-report-v1 lines for atto-borrow-conform cross-check.
//! AttoIndex facts (single source / --check), extra flags:
//!   --index OUT.jsonl [--index-unit LOGICAL/PATH.atto] [--compiler-git-sha <40 hex>]
//!   writes atto-index-facts-v1 lines (diagnostic header only on rejection).
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

enum Input {
    Single(String),
    Check(String),
    Discovered(String),
    Package { root: String, entry: String },
    LockedPackage { root: String, entry: String, digest: String },
}

fn usage() -> ExitCode {
    eprintln!("usage: attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --diagnostics-v1 FILE UNIT COMPILER_GIT_SHA\n       attoc --diagnostics-v2 FILE UNIT COMPILER_GIT_SHA\n       attoc --diagnostics-recheck-v1 ORIGINAL CANDIDATE UNIT COMPILER_GIT_SHA PLAN_SHA256\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto --trusted-lock-sha256 DIGEST [-o out.wasm]");
    ExitCode::from(2)
}

fn valid_index_unit(path: &str) -> bool {
    !path.is_empty() && !path.contains(':') && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect(); 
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
        let read = |path: &str| -> std::io::Result<String> {
            let mut source = String::new();
            std::fs::File::open(path)?.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)?;
            Ok(source)
        };
        let (original, candidate) = match (read(&raw[1]), read(&raw[2])) {
            (Ok(original), Ok(candidate)) => (original, candidate),
            _ => return ExitCode::from(2),
        };
        return match atto_compiler::diag::recheck_v1(&original, &candidate, &raw[3], &raw[4], &raw[5]) {
            Ok((accepted, report)) => {
                use std::io::Write;
                let mut out = std::io::stdout().lock();
                if writeln!(out, "{report}").and_then(|_| out.flush()).is_err() { ExitCode::from(2) }
                else if accepted { ExitCode::SUCCESS } else { ExitCode::from(1) }
            }
            Err(message) => { eprintln!("{message}"); ExitCode::from(2) }
        };
    }
    // Explicit report-only pilot; do not advertise full JSONL CLI support.
    if raw.first().is_some_and(|s| s == "--portable-name-diagnostics-v1") {
        if raw.len() != 3 { return ExitCode::from(2); }
        let mut source = String::new();
        if std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err() {
            return ExitCode::from(2);
        }
        return match atto_compiler::diag::portable_name_v1(&source, &raw[2]) {
            Ok(None) => ExitCode::SUCCESS,
            Ok(Some(record)) => {
                use std::io::Write;
                let mut err = std::io::stderr().lock();
                if writeln!(err, "{record}").and_then(|_| err.flush()).is_err() { ExitCode::from(2) }
                else { ExitCode::from(1) }
            }
            Err(_) => ExitCode::from(2),
        };
    }
    if raw.first().is_some_and(|s| matches!(s.as_str(), "--diagnostics-v1" | "--diagnostics-v2")) {
        if raw.len() != 4 { return usage(); }
        let mut source = String::new();
        if std::fs::File::open(&raw[1]).and_then(|f| f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err() {
            return ExitCode::from(2);
        }
        let result = if raw[0] == "--diagnostics-v2" {
            atto_compiler::diag::report_v2(&source, &raw[2], &raw[3])
        } else {
            atto_compiler::diag::report_v1(&source, &raw[2], &raw[3])
        };
        return match result {
            Ok((accepted, report)) => {
                use std::io::Write;
                let mut out = std::io::stdout().lock();
                if writeln!(out, "{report}").and_then(|_| out.flush()).is_err() {
                    ExitCode::from(2)
                } else if accepted { ExitCode::SUCCESS } else { ExitCode::from(1) }
            }
            Err(message) => { eprintln!("{message}"); ExitCode::from(2) }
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
    let mut args = Vec::new();
    let mut strict = false;
    let mut javascript = false;
    let mut owned_unwind = false;
    let mut coverage = false;
    let (mut report_path, mut compiler_sha, mut case) = (None, None, None);
    let (mut index_path, mut index_unit): (Option<String>, Option<String>) = (None, None);
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
        if let Some(mode) = a.strip_prefix("--coverage=") {
            if mode != "functions" || coverage {
                eprintln!("E_COVERAGE_UNSUPPORTED: only --coverage=functions is implemented");
                return ExitCode::from(2);
            }
            coverage = true;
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
    if coverage && (owned_unwind || javascript || strict || report_path.is_some()) {
        eprintln!("coverage cannot be combined with alternate emitters or borrow reports");
        return ExitCode::from(2);
    }
    if owned_unwind && (javascript || strict || report_path.is_some() || compiler_sha.is_some() || case.is_some()) { return usage(); }
    if javascript && (strict || report_path.is_some() || compiler_sha.is_some() || case.is_some()) {
        eprintln!("JavaScript output is single-source only and cannot be combined with strict or borrow reports");
        return ExitCode::from(2);
    }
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
        println!("usage: attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --diagnostics-v1 FILE UNIT COMPILER_GIT_SHA\n       attoc --diagnostics-v2 FILE UNIT COMPILER_GIT_SHA\n       attoc --diagnostics-recheck-v1 ORIGINAL CANDIDATE UNIT COMPILER_GIT_SHA PLAN_SHA256\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]");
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
        if !valid_index_unit(index_unit.as_deref().unwrap_or(source_path)) {
            eprintln!("E_INDEX_UNIT_ID: expected canonical workspace-relative unit path; no facts published");
            return ExitCode::from(2);
        }
    }
    let mut external_index_dependency = false;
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
            if report_path.is_some() || index_path.is_some() { report_source = Some(source.as_bytes().to_vec()); }
            if coverage {
                (path, atto_compiler::compile_function_coverage(&source))
            } else if owned_unwind {
                (path, atto_compiler::compile_owned_unwind_v1(&source))
            } else if javascript {
                (path, atto_compiler::compile_js(&source).map(String::into_bytes))
            } else if strict {
                (path, atto_compiler::compile_verified_strict(&source))
            } else {
            // A caller-relative logical path enables use default namespace(N)
            // without leaking the host's absolute directory into symbol IDs.
            let source_path = Path::new(&path);
            let relative = if source_path.is_absolute() {
                std::env::current_dir().ok().and_then(|cwd|
                    source_path.strip_prefix(cwd).ok().map(|p| p.to_path_buf()))
            } else { Some(source_path.to_path_buf()) };
            let result = match relative {
                Some(name) => match std::env::current_dir().and_then(|p| p.canonicalize()) {
                    Ok(root) => atto_compiler::compile_with_imports(&source, name.as_path(), |path| {
                        // Do not publish root-only freshness for a linked input.
                        if index_path.is_some() {
                            external_index_dependency = true;
                            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
                                "index v1 requires a closed source unit; linked dependency facts unsupported"));
                        }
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
                    }),
                    Err(_) => atto_compiler::compile_with_path(&source, name.as_path()),
                },
                None => atto_compiler::compile(&source),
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
    if let Some(out) = &index_path {
        if external_index_dependency {
            eprintln!("E_INDEX_DEPENDENCY_UNVERIFIED: linked unit requires dependency manifest; no facts published");
            return ExitCode::from(2);
        }
        let Some(source) = &report_source else {
            eprintln!("--index supports single-source compiles only");
            return ExitCode::from(2);
        };
        let records = atto_compiler::index_export::finish();
        let digest = atto_compiler::sha256::hex_digest(source);
        let text = String::from_utf8_lossy(source);
        let unit = index_unit.clone().unwrap_or_else(|| label.clone());
        let ctx = atto_compiler::index_export::FactsContext {
            unit: &unit,
            source: &text,
            source_sha256: &digest,
            compiler: "atto-source.rs",
            compiler_version: env!("CARGO_PKG_VERSION"),
            compiler_git_sha: compiler_sha.as_deref(),
            rejected: compiled.as_ref().err(),
        };
        // A rejected compilation has no publishable checked unit. Preserve
        // the diagnostic header, but keep provisional function prefixes out
        // of the cross-backend CLI evidence stream.
        let published = if compiled.is_ok() { records.as_slice() } else { &[] };
        if std::fs::write(out, atto_compiler::index_export::facts_lines(published, &ctx)).is_err() {
            eprintln!("{out}: cannot write index facts");
            return ExitCode::from(2);
        }
    }
    if let Some(out) = &report_path {
        let Some(source) = &report_source else {
            eprintln!("--borrow-report supports single-source compiles only");
            return ExitCode::from(2);
        };
        let mut records = atto_compiler::borrow_export::finish();
        if let Err(d) = &compiled {
            if !records.iter().any(|r| r.local.is_some()) {
                records.push(atto_compiler::borrow_export::Record {
                    function: "<module>".to_string(),
                    local: Some((d.code.to_string(), d.message.clone())),
                    mir: Err("rejected before per-function ownership analysis".to_string()),
                    prefix_at_error: false,
                });
            }
        }
        let digest = atto_compiler::sha256::hex_digest(source);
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
                    eprintln!("{output}: cannot write compiler output");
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
            ExitCode::from(1)
        }
    }
}
