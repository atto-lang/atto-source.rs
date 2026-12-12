//! Native CLI for browser-guest Wasm compilation.
//! Single source: attoc input.atto [-o out.wasm]
//! Report-only bounded scalar arithmetic: attoc --verify-audit-scalar-v1 FILE UNIT CALLABLE
//! Partial escape evidence: attoc --escape-new-seed-v1 FILE UNIT
//! Syntax check: attoc --check input.atto
//! Linked package: attoc --package-root DIR --entry src/main.atto [-o out.wasm]
//! Discovered package: attoc --package path/to/main.atto [-o out.wasm]
//! Borrow conformance (single source only), extra flags:
//!   --borrow-report OUT.jsonl --compiler-git-sha <40 hex> [--case ID]
//!   writes atto-borrow-backend-report-v1 lines for atto-borrow-conform cross-check.
//! AttoIndex facts (single source / --check), extra flags:
//!   --index OUT.jsonl [--index-unit LOGICAL/PATH.atto] [--compiler-git-sha <40 hex>]
//!   writes atto-index-facts-v1 lines (diagnostic header only on rejection).
//! Coverage instrumentation (single source), extra flags:
//!   --coverage=full --coverage-map MAP.json [--index-unit PATH] -o out.wasm
//!   exports saturating counters __atto_cov_<n>; MAP.json is an atto-coverage v1 map.
//!   Experimental --coverage-site-getters instead exports read-only () -> i64
//!   __atto_cov_site_<n> functions and atto.coverage.sites.v1 metadata.
//! PR analysis: --coverage-git-tree FULL_OID additionally requires --index and
//!   --index-unit. This is an operator-declared tree, not Git membership proof.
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
    eprintln!("usage: attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions|--coverage=full] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto --trusted-lock-sha256 DIGEST [-o out.wasm]");
    ExitCode::from(2)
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

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if matches!(raw.as_slice(), [f] if f == "--instrument-capabilities") {
        print!("{}", instrument_capabilities());
        return ExitCode::SUCCESS;
    } 
    if raw.first().is_some_and(|s|s=="--sequence-heap32-wasm-v1"||s=="--growing-array-host-backed-v1"||s=="--host-backed-task-v1"){
        if raw.len()!=4||raw[2]!="-o"||raw[1].starts_with('-')||!raw[3].ends_with(".wasm"){return usage();}
        // Do not open directories, symlinks, or named pipes as source input.
        if !std::fs::symlink_metadata(&raw[1]).is_ok_and(|m|m.is_file()) { return ExitCode::from(2); }
        let mut source=String::new();
        if std::fs::File::open(&raw[1]).and_then(|f|f.take((atto_compiler::SOURCE_CAP+1) as u64).read_to_string(&mut source)).is_err(){return ExitCode::from(2);}
        if source.len()>atto_compiler::SOURCE_CAP{return ExitCode::from(2);}
        let compiled=if raw[0]=="--host-backed-task-v1" {atto_compiler::compile_host_backed_task_v1(&source)} else if raw[0]=="--growing-array-host-backed-v1" {atto_compiler::compile_growing_array_host_backed_v1(&source)} else {atto_compiler::compile_sequence_heap32_v1(&source)};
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

    let (mut report_path, mut compiler_sha, mut case) = (None, None, None);
    let (mut index_path, mut index_unit): (Option<String>, Option<String>) = (None, None);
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
        if let Some(mode) = a.strip_prefix("--coverage=") {
            if mode != "functions" || coverage || full_coverage {
                eprintln!("E_COVERAGE_UNSUPPORTED: expected exactly one coverage mode");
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
    if coverage_site_getters && !full_coverage {
        eprintln!("--coverage-site-getters requires --coverage=full");
        return ExitCode::from(2);
    }
    if coverage_git_tree.is_some() && (!full_coverage || coverage_map.is_none() || index_path.is_none()
        || !index_unit.as_deref().is_some_and(valid_pr_unit)) {
        eprintln!("--coverage-git-tree requires coverage, map, index and canonical logical --index-unit");
        return ExitCode::from(2);
    }
    if (coverage || full_coverage) && (owned_unwind || javascript || strict || report_path.is_some()) {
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
    } else if index_unit.is_some() && !full_coverage {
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
        println!("usage: attoc [--verify=strict|--emit=js|--owned-unwind-v1|--coverage=functions|--coverage=full] <input.atto> [-o out.wasm]\n       attoc --check <input.atto>\n       attoc --package <input.atto> [-o out.wasm]\n       attoc --package-root DIR --entry relative.atto [-o out.wasm]");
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
        if !atto_compiler::valid_index_unit(index_unit.as_deref().unwrap_or(source_path)) {
            eprintln!("E_INDEX_UNIT_ID: expected canonical workspace-relative unit path; no facts published");
            return ExitCode::from(2);
        }
    }
    let cov_source_path = match &input { Input::Single(p) => Some(p.clone()), _ => None };
    if full_coverage || coverage_map.is_some() {
        if !full_coverage || coverage_map.is_none() || cov_source_path.is_none() || javascript || strict
            || owned_unwind || report_path.is_some() {
            eprintln!("E_COVERAGE_UNSUPPORTED: --coverage=full requires --coverage-map MAP.json and a single-source Wasm compile \
                       (not --check, --package, --emit=js, --verify=strict, --owned-unwind-v1 or borrow reports)");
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
            if report_path.is_some() || index_path.is_some() || full_coverage { report_source = Some(source.as_bytes().to_vec()); }
            if full_coverage {
                let logical = index_unit.as_deref().unwrap_or(&path);
                let result = atto_compiler::compile_full_coverage(&source, Path::new(logical));
                (path, result)
            } else if coverage {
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
        index_records = Some(records);
    }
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
        let manifest = if let Some(records) = &index_records {
            if let Err(reason) = atto_compiler::coverage_export::verify_index_sites(&unit, &sites, records) {
                eprintln!("coverage/index identity mismatch: {reason}");
                return ExitCode::from(2);
            }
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

/// atto.tool-hooks.v1 capability manifest (atto-common-source
/// docs/TOOL_HOOKS_V1.md §7). Every hook this backend does not generate is
/// declared `unsupported` (invariant I8). Validate with
/// `attoc --instrument-capabilities | atto-hooks-conform capabilities -`.
fn instrument_capabilities() -> String {
    // Hooks emitted for every tool that consumes them.
    const SUPPORTED: &[&str] = &[
        "fn.enter", "stmt", "branch.arm", "branch.else_implicit", "call",
        "actor.spawn", "actor.send", "actor.receive",
    ];
    // Indexed as statement/guard sites, but the coverage profile refuses any
    // program containing them (E_COVERAGE_UNSUPPORTED), so no coverage probe is
    // ever emitted. I8: say so per tool instead of claiming them.
    const INDEX_ONLY: &[&str] = &["error.throw", "error.raise"];
    const COVERAGE_REFUSED: &[&str] = &["error.catch", "error.recover", "cleanup.defer", "cleanup.finally"];
    const UNSUPPORTED: &[&str] = &[
        "fn.exit.normal", "fn.exit.throw", "fn.exit.raise", "fn.exit.panic", "fn.exit.cancel",
        "alloc", "free", "actor.exit", "actor.restart", "task.suspend", "task.resume",
        "boundary.http", "boundary.tcp", "boundary.file", "boundary.db",
    ];
    let hooks: Vec<String> = SUPPORTED.iter().map(|h| format!("    \"{h}\": \"supported\""))
        .chain(INDEX_ONLY.iter().map(|h| format!("    \"{h}\": {{\"index\": \"supported\", \"coverage\": \"unsupported\", \"*\": \"unsupported\"}}")))
        .chain(COVERAGE_REFUSED.iter().map(|h| format!("    \"{h}\": \"unsupported\"")))
        .chain(UNSUPPORTED.iter().map(|h| format!("    \"{h}\": \"unsupported\"")))
        .collect();
    format!(
        "{{\n  \"schema\": \"atto.tool-hooks.capabilities.v1\",\n  \"backend\": \"atto-source.rs\",\n  \"compiler_version\": \"{}\",\n  \"contract\": \"atto.tool-hooks.v1\",\n  \"scope\": \"wasm32 browser guest; coverage limited to the checked synchronous scalar Wasm profile: programs with throw/raise/trap/catch/defer/recover/finally fail closed with E_COVERAGE_UNSUPPORTED, so coverage is L1\",\n  \"flags\": {{\"index\": \"--index OUT.jsonl\", \"coverage\": \"--coverage=full --coverage-map MAP.json [--static-manifest-sha256 HEX]\"}},\n  \"tools\": {{\n    \"index\": {{\"modes\": [\"aot\"], \"level\": \"L2\"}},\n    \"coverage\": {{\"modes\": [\"aot\"], \"level\": \"L1\"}},\n    \"profiler\": {{\"modes\": [], \"level\": \"L0\"}},\n    \"debugger\": {{\"modes\": [], \"level\": \"L0\"}},\n    \"tracer\": {{\"modes\": [], \"level\": \"L0\"}}\n  }},\n  \"hooks\": {{\n{}\n  }}\n}}\n",
        env!("CARGO_PKG_VERSION"), hooks.join(",\n"))
}
