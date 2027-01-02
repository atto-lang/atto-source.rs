//! Runs compiled actors in the real tenant VM, compiled to native code by both AttoAssembly backends. Needs a checkout of
//! atto-source.llvm in `ATTO_LLVM_SOURCE` and a C++17 compiler, so it has to be asked for:
//! `cargo test --test tenant_vm -- --ignored --nocapture`.
use atto_nominal_attoassembly::Word;
use std::path::{Path, PathBuf};
use std::process::Command;

fn cxx(arguments: &[&Path]) {
    let runtime = PathBuf::from(std::env::var_os("ATTO_LLVM_SOURCE").expect("ATTO_LLVM_SOURCE")).join("src/main/cpp");
    let mut command = Command::new("c++");
    command.args(["-std=c++17", "-O2", "-pthread", "-I"]).arg(&runtime);
    for argument in arguments {
        if argument.starts_with("runtime") {
            command.arg(runtime.join("oreslang").join(argument));
        } else {
            command.arg(argument);
        }
    }
    assert!(command.status().expect("a C++ compiler").success());
}

/// What a word of a reply is, as in actors.tsv.
fn letters(word: &Word) -> String {
    match word {
        Word::Text => "s".into(),
        Word::Array(element) => format!("a({})", element.iter().map(letters).collect::<String>()),
        _ => "n".into(),
    }
}

/// The program `name` as one guest from each backend, linked with the host.
/// Also what the words of a reply of each actor are.
fn hosts(folder: &Path, name: &str) -> (Vec<(&'static str, PathBuf)>, Vec<String>) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/actors")
        .join(name)
        .with_extension("atto");
    let program = atto_nominal_source::parse_file(&source).expect("a checked program");
    let actors = atto_nominal_attoassembly::compile(&program).expect("compiles");
    let modules: Vec<&[u8]> = actors.iter().map(|actor| actor.module.as_slice()).collect();
    let clang = atto_assembly_llvm::Clang::new("clang").expect("clang");
    let guests = [
        (
            "cranelift",
            atto_assembly_cranelift::compile_tenant_module(&modules).expect("a guest"),
        ),
        ("llvm", clang.compile_tenant_module(&modules).expect("a guest")),
    ];
    let kinds = |actor: &atto_nominal_attoassembly::Actor| actor.reply_words.iter().map(letters).collect();
    let linked = std::thread::scope(|scope| {
        let links = guests.map(|(backend, guest)| {
            scope.spawn(move || {
                let (object, host) = (folder.join(format!("{name}-{backend}.o")), folder.join(format!("{name}-{backend}")));
                std::fs::write(&object, guest).expect("write");
                let (flag, main, runtime) = (Path::new("-o"), folder.join("host.o"), folder.join("runtime.o"));
                cxx(&[&object, &main, &runtime, flag, &host]);
                (backend, host)
            })
        });
        links.into_iter().map(|link| link.join().expect("linked")).collect()
    });
    (linked, actors.iter().map(kinds).collect())
}

#[test]
#[ignore = "needs ATTO_LLVM_SOURCE and a C++17 compiler"]
fn actors_answer_the_shared_cases() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tenant_vm");
    std::fs::create_dir_all(&folder).expect("folder");
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tenant_host.cpp");
    let (compile, out) = (Path::new("-c"), Path::new("-o"));
    std::thread::scope(|scope| {
        scope.spawn(|| cxx(&[compile, Path::new("runtime/TenantVm.cpp"), out, &folder.join("runtime.o")]));
        scope.spawn(|| cxx(&[compile, &host, out, &folder.join("host.o")]));
    });
    let cases = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases.tsv")).expect("the cases");
    let cases: Vec<Vec<&str>> = (cases.lines().filter(|line| !line.starts_with('#')))
        .map(|line| line.split('\t').collect())
        .collect();
    let mut guests: Vec<&str> = cases.iter().map(|case| case[1]).collect();
    guests.sort_unstable();
    guests.dedup();
    let mut passed = 0;
    for guest in guests {
        let (linked, replies) = hosts(&folder, guest);
        for (backend, host) in linked {
            for case in cases.iter().filter(|case| case[1] == guest) {
                let [name, _, kind, deadline, messages, answers, end] = case[..] else {
                    panic!("{case:?}")
                };
                let run = Command::new(&host)
                    .args([kind, deadline, &replies[kind.parse::<usize>().expect("a kind")]])
                    .args(messages.split(' '))
                    .output()
                    .expect("run");
                let text = String::from_utf8_lossy(&run.stdout);
                let (given, ended) = text.trim_end().split_once(" | ").unwrap_or((&text, ""));
                assert!(run.status.success(), "{name} with {backend}: {} {text}", run.status);
                assert_eq!(given, answers, "{name} with {backend}");
                assert!(end == "-" || ended == end, "{name} with {backend}: {ended} instead of {end}");
                passed += 1;
            }
        }
    }
    println!("{passed} of {} passed", 2 * cases.len());
    assert_eq!(passed, 2 * cases.len());
}
