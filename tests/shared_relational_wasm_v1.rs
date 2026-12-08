//! Real Rust compiler -> generated Wasm -> Node execution; no host-model substitution.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const CASES: &[(&str, &str, &str, &str)] = &[
    ("query_bounds", "query", include_str!("fixtures/shared-relational-v1/stdlib/core/query_bounds.atto"), include_str!("fixtures/shared-relational-v1/conformance/relational/query_bounds.atto")),
    ("query_truth", "truth", include_str!("fixtures/shared-relational-v1/stdlib/core/query_truth.atto"), include_str!("fixtures/shared-relational-v1/conformance/relational/query_truth.atto")),
    ("query_range", "ranges", include_str!("fixtures/shared-relational-v1/stdlib/core/query_range.atto"), include_str!("fixtures/shared-relational-v1/conformance/relational/query_range.atto")),
];

fn standalone(name: &str, alias: &str, core: &str, entry: &str) -> String {
    // Explicit test-only adaptation. Canonical module resolution is not certified.
    let header = format!("import module {alias} from \"stdlib/core/{name}.atto\";\n");
    let body = entry.strip_prefix(&header).expect("exact fixture import");
    assert!(!body.contains("import"));
    let qualifier = format!("{alias}.");
    assert!(body.contains(&qualifier));
    format!("{core}\n{}", body.replace(&qualifier, ""))
}

fn run(source: &str) {
    let wasm = compile(source).expect("relational scalar source should compile");
    let script = r#"
const m = new WebAssembly.Module(require('node:fs').readFileSync(0));
const imports = Object.create(null);
for (const {module,name,kind} of WebAssembly.Module.imports(m)) {
  if (kind !== 'function') throw Error('unexpected imported resource');
  (imports[module] ??= Object.create(null))[name] = () => { throw Error('unexpected host effect'); };
}
const i = new WebAssembly.Instance(m, imports);
if (i.exports.main() !== 0n) throw Error('guest did not return zero');
if (i.exports.panic_code && i.exports.panic_code.value !== 0) throw Error('guest panic');
"#;
    let mut child = Command::new("node").args(["-e", script])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required; no skip");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

#[test]
fn pinned_core_and_explicitly_adapted_entries_execute() {
    for &(name, alias, core, entry) in CASES {
        run(&standalone(name, alias, core, entry));
    }
}

#[test]
fn relational_negative_compilation_controls() {
    let core = CASES[0].2;
    for body in ["return query_row_valid(true, 0);", "return query_row_valid(0);"] {
        let source = format!("{core}\npub fnc main() -> bool {{ {body} }}");
        assert!(compile(&source).is_err(), "invalid typed call admitted: {body}");
    }
}
