//! Actual emitted Wasm guest equivalence. Node.js is explicitly required.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const RUNNER: &str = r#"
const bytes = require('node:fs').readFileSync(0);
const m = new WebAssembly.Module(bytes);
if (WebAssembly.Module.imports(m).length !== 0) throw Error('unexpected host imports');
const i = new WebAssembly.Instance(m, {});
if (i.exports.main() !== 42n) throw Error('wrong guest result');
if (i.exports.panic_code?.value !== 0) throw Error('missing or nonzero panic code');
process.stdout.write('SCALAR_ALIAS_GUEST_42\n');
"#;

fn execute(bytes: &[u8]) {
    let mut child = Command::new("node")
        .args(["-e", RUNNER])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("explicit Wasm guest qualification requires Node.js");
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, b"SCALAR_ALIAS_GUEST_42\n");
}

#[test]
#[ignore = "requires Node.js; invoke explicitly in hosted guest qualification"]
fn scalar_alias_guests_observe_bindings_and_preserve_wasm() {
    for (kind, literal, result) in [
        ("int", "42", "return item;"),
        ("bool", "true", "if item then return 42; fi return 0;"),
        ("bool", "false", "if item then return 0; fi return 42;"),
    ] {
        let control = format!("pub fnc main(): int {{ const {kind} item = {literal}; {result} }}");
        let expected = compile(&control).expect("primitive control");
        execute(&expected);
        for declarations in [
            format!("denote type LocalScalar = {kind};"),
            format!("denote type BaseScalar = {kind}; denote type LocalScalar = BaseScalar;"),
            format!("denote type LocalScalar = BaseScalar; denote type BaseScalar = {kind};"),
        ] {
            let source = format!("{declarations} pub fnc main(): int {{ const LocalScalar item = {literal}; {result} }}");
            let actual = compile(&source).unwrap_or_else(|d| panic!("{source}: {}", d.render()));
            assert_eq!(actual, expected, "{source}");
            execute(&actual);
            println!("SCALAR_ALIAS_GUEST_PASS {kind} {literal} {declarations}");
        }
    }
}
