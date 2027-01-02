//! Check the actual nominal package graph without emitting backend code.
use atto_nominal_source::{check_file, parse_file};
use std::path::Path;

fn main() {
    let mut failed = false;
    let mut paths = std::env::args_os().skip(1).peekable();
    let library = paths.peek().is_some_and(|argument| argument == "--library");
    if library {
        paths.next();
    }
    for path in paths {
        let source = Path::new(&path);
        if library {
            match check_file(source) {
                Ok(()) => println!("ATTO_NOMINAL_LIBRARY_CHECK_PASS source={}", source.display()),
                Err(error) => {
                    eprintln!("{}: {error}", source.display());
                    failed = true;
                }
            }
            continue;
        }
        match parse_file(source) {
            Ok(program) => println!(
                "ATTO_NOMINAL_GRAPH_CHECK_PASS source={} functions={} actors={} http={} root_suspends={}",
                source.display(), program.functions.len(), program.actors.len(),
                program.uses_http, program.root_suspends
            ),
            Err(error) => {
                eprintln!("{}: {error}", source.display());
                failed = true;
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}
