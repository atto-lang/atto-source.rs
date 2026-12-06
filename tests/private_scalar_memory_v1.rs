use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = include_str!("fixtures/agent-budget-private-memory-v1.atto");

#[test]
fn exact_budget_guest_with_fixed_private_memory() {
    let ordinary = atto_compiler::compile(SOURCE).expect("ordinary scalar guest");
    let private = atto_compiler::compile_private_scalar_memory_v1(SOURCE).expect("private scalar guest");
    assert_eq!(ordinary, atto_compiler::compile(SOURCE).unwrap());
    assert_eq!(private, atto_compiler::compile_private_scalar_memory_v1(SOURCE).unwrap());
    for (bytes, expected_memory) in [(ordinary, "0"), (private, "1")] {
        let script = r#"
const assert=require('node:assert/strict');
const bytes=require('node:fs').readFileSync(0);
const mod=new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(mod),[]);
const inst=new WebAssembly.Instance(mod,{});
assert.equal(inst.exports.main(),42n);
assert.equal(inst.exports.panic_code.value,0);
if(process.argv[1]==='1'){
    assert.ok(inst.exports.memory instanceof WebAssembly.Memory);
    assert.equal(inst.exports.memory.buffer.byteLength,65536);
    assert.throws(()=>inst.exports.memory.grow(1),RangeError);
    const other=new WebAssembly.Instance(mod,{});
    new Uint8Array(inst.exports.memory.buffer)[0]=17;
    assert.equal(new Uint8Array(other.exports.memory.buffer)[0],0);
}else{
    assert.equal(inst.exports.memory,undefined);
}
"#;
        let mut child = Command::new("node").args(["-e", script, expected_memory])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node is required");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}
#[test]
fn restricted_profile_rejects_non_scalar_entry_and_io() {
    for source in [
        "pub fnc main(): bool { return true; }",
        "pub fnc main(int x): int { return x; }",
        "pub fnc main(): int { stdio.println(42); return 42; }",
        "pub fnc main(): int { return ; }",
    ] {
        assert!(atto_compiler::compile_private_scalar_memory_v1(source).is_err(), "accepted {source}");
    }
}
