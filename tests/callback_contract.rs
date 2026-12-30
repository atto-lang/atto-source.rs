use atto_compiler::callback_contract::{compile, Contract};
const ONCE: Contract = Contract {
    callback: "notify",
    after: None,
    min: 1,
    max: 1,
};
const ORDERED: Contract = Contract {
    after: Some("commit"),
    ..ONCE
};

fn source(body: &str) -> String {
    format!("pub fnc main(): int {{\nval notify = |n| : int -> n * 2;\n{body}\n}}")
}
fn ordered(body: &str) -> String {
    source(&format!("val commit = |n| : int -> n + 1;\n{body}"))
}

#[test]
fn duplicate_reports_offending_call() {
    let s = source("val prior = notify(4);\nreturn notify(21);");
    assert!(atto_compiler::compile(&s).is_ok());
    let e = compile(&s, &ONCE).unwrap_err();
    assert_eq!((e.code, e.pos.line), ("E_CALLBACK_MAX", 4));
    let twice = Contract {
        min: 2,
        max: 2,
        ..ONCE
    };
    assert_eq!(
        compile(&s, &twice).unwrap(),
        atto_compiler::compile(&s).unwrap()
    );
}

#[test]
fn branches_are_alternatives_and_each_return_has_an_obligation() {
    let s = source("if true { return notify(21); } else { return notify(4); }");
    assert!(compile(&s, &ONCE).is_ok());
    let missing = source("if false { return notify(4); }\nreturn 7;");
    let e = compile(&missing, &ONCE).unwrap_err();
    assert_eq!((e.code, e.pos.line), ("E_CALLBACK_MIN", 4));
    assert!(compile(&missing, &Contract { min: 0, ..ONCE }).is_ok());
}

#[test]
fn order_tracks_normal_edges_and_original_lines() {
    let s = ordered("val pending = notify(1);\nreturn commit(20);");
    let e = compile(&s, &ORDERED).unwrap_err();
    assert_eq!((e.code, e.pos.line), ("E_CALLBACK_ORDER", 4));
    let bypass = ordered("if false { val ignored = commit(1); }\nreturn notify(21);");
    assert_eq!(
        compile(&bypass, &ORDERED).unwrap_err().code,
        "E_CALLBACK_ORDER"
    );
    let good = ordered("val ready = commit(20);\nreturn notify(21);");
    assert_eq!(
        compile(&good, &ORDERED).unwrap(),
        atto_compiler::compile(&good).unwrap()
    );
}

#[test]
fn unsupported_or_misbound_contract_fails_closed() {
    for s in [
        source("while false { val n = notify(1); } return 1;"),
        source("return notify(1);"),
    ] {
        assert!(compile(&s, &ORDERED).is_err());
    }
    assert!(compile(&source("return notify(1);"), &Contract { min: 2, ..ONCE }).is_err());
    assert!(compile(
        &source("while false { val n = notify(1); } return 1;"),
        &ONCE
    )
    .is_err());
}

#[test]
fn run_real_wasm() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let examples = [
        (
            ordered("val first = commit(20); return first + notify(21);"),
            ORDERED,
            63,
        ),
        (
            source("if false { return notify(4); } return 7;"),
            Contract { min: 0, ..ONCE },
            7,
        ),
        (
            source("return notify(10) + notify(11);"),
            Contract {
                min: 2,
                max: 2,
                ..ONCE
            },
            42,
        ),
    ];
    for (text, contract, result) in examples {
        let bytes = compile(&text, &contract).unwrap();
        let js = "const b=require('node:fs').readFileSync(0); const m=new WebAssembly.Instance(new WebAssembly.Module(b),{}); require('node:assert/strict').equal(m.exports.main(),BigInt(process.argv[1]));";
        let mut child = Command::new("node")
            .args(["-e", js, &result.to_string()])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success());
    }
}
