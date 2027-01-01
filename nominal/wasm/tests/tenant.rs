//! Compiles the actors in `tenant/` for a tenant VM and runs them in the small one of `tenant.mjs`.
use std::path::{Path, PathBuf};
use std::process::Command;

fn compile(source: &Path) -> Result<Vec<u8>, String> {
    atto_nominal_wasm::compile_tenant(&atto_nominal_source::parse_file(source)?, 16384)
}

fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).canonicalize().expect("folder").join(name);
    std::fs::create_dir_all(&folder).expect("folder");
    folder
}

#[test]
fn actors_answer_typed_messages() {
    let (sources, output) = (Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"), folder("tenant"));
    for name in ["shop", "echo", "office", "careful"] {
        let source = sources.join("tenant").join(name).with_extension("atto");
        let module = compile(&source).expect("compiles");
        assert_eq!(compile(&source).as_ref(), Ok(&module), "the same module every time");
        std::fs::write(output.join(name).with_extension("wasm"), module).expect("write");
    }
    let done = Command::new("node")
        .arg(sources.join("tenant.mjs"))
        .arg(&output)
        .output()
        .expect("node");
    let printed = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{printed}{}", String::from_utf8_lossy(&done.stderr));
    assert!(printed.ends_with("13 of 13 passed\n"), "{printed}");
}

fn refusal(name: &str, source: &str) -> String {
    let path = folder("refused").join(name);
    std::fs::write(&path, source).expect("write");
    compile(&path).expect_err("must be refused")
}

#[test]
fn what_a_tenant_vm_cannot_do_is_refused_by_name() {
    let actor = |body: &str, more: &str| {
        format!(
            "define actor A as\n  susp receive(ActorMail<int> mail): void {{ {body} }}\n{more}end\npub fnc main(): int {{ return 0; }}\n"
        )
    };
    let cases = [
        ("print", actor("stdio.println(1);", ""), "printing or a clock in a tenant VM"),
        (
            "clock",
            actor("val int now = process.monotonic_ns(); if now < 0 do return; fi", ""),
            "printing or a clock",
        ),
        ("wait", actor("await sleep(1ms);", ""), "await"),
        ("end", actor("", "  tear_down(): void { }\n"), "tear_down of actor A"),
        ("none", "pub fnc main(): int { return 0; }\n".into(), "declares no actor"),
    ];
    for (name, source, expected) in cases {
        let error = refusal(&format!("{name}.atto"), &source);
        assert!(error.contains(expected), "{name}: {error}");
    }
}
