//! Report one checker-backed move origin in the closed portable move profile.
//! Usage: diagnostics_v4_move SHA < main.atto. Exit 1 rejected, 2 out of scope.
use atto_compiler::{diag::portable_move_spans_v1, COMPILER_VERSION, SOURCE_CAP};
use std::{io::Read, process::ExitCode};

fn run() -> Option<ExitCode> {
    let mut args = std::env::args().skip(1);
    let sha = args.next()?;
    if args.next().is_some()
        || sha.len() != 40
        || sha.bytes().all(|b| b == b'0')
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut source = String::new();
    std::io::stdin()
        .take(SOURCE_CAP as u64 + 1)
        .read_to_string(&mut source)
        .ok()?;
    let spans = portable_move_spans_v1(&source)?;
    let range =
        |r: std::ops::Range<usize>| format!(r#"{{"start_byte":{},"end_byte":{}}}"#, r.start, r.end);
    println!(
        concat!(
            r#"{{"schema":"atto-compiler-diagnostics-v4","unit":"main.atto","source_sha256":"{}","#,
            r#""compiler":"atto-source.rs","compiler_version":"{}","compiler_git_sha":"{}","#,
            r#""backend":"wasm","target":"wasm32-browser","outcome":"rejected","profile_compliance":"NOT_VERIFIED","#,
            r#""diagnostics":[{{"code":"E_MOVED","severity":"error","phase":"check","category":"ownership","#,
            r#""message":"Use after ownership transfer","expected":null,"actual":null,"rule":"strict_ownership","#,
            r#""fixes":[],"primary_span":{},"related":[{{"role":"origin","span":{}}}]}}]}}"#
        ),
        spans.source_sha256,
        COMPILER_VERSION,
        sha,
        range(spans.access),
        range(spans.origin)
    );
    Some(ExitCode::from(1))
}

fn main() -> ExitCode {
    run().unwrap_or(ExitCode::from(2))
}
