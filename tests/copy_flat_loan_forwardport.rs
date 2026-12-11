//! Historical #760 flat-copy slice on current browser compiler.
//! No nested mutable graph or cross-backend admission claim.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

fn execute(source: &str) {
    let bytes = compile(source).unwrap_or_else(|d| panic!("{source}: {d}"));
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    assert_eq!(compile(source).unwrap(), bytes);
    let mut child = Command::new("node")
        .args(["-e", "const fs=require('node:fs');const assert=require('node:assert/strict');(async()=>{const bytes=fs.readFileSync(0);assert.ok(WebAssembly.validate(bytes));const {instance}=await WebAssembly.instantiate(bytes,{atto:{}});assert.equal(instance.exports.main(),42n);if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);})().catch(e=>{console.error(e);process.exitCode=1;});"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Node required for actual Wasm execution");
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{source}: {}", String::from_utf8_lossy(&result.stderr));
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
}

#[test]
fn live_exclusive_loan_denies_both_copy_operators() {
    let shallow = include_str!("fixtures/fail/998-copy-shallow-exclusive-loan.atto");
    assert_eq!(shallow.matches("copy! original").count(), 1);
    let deep = shallow.replace("copy! original", "copy!! original");
    for source in [shallow, deep.as_str()] {
        assert_eq!(compile(source).unwrap_err().code, "E_BORROW");
    }
}

#[test]
fn independent_flat_roots_allow_separate_exclusive_loans() {
    let shallow = include_str!("fixtures/pass/copy-flat-exclusive-loan-roundtrip.atto");
    assert_eq!(shallow.matches("copy! original").count(), 1);
    let deep = shallow.replace("copy! original", "copy!! original");
    for source in [shallow, deep.as_str()] {
        execute(source);
    }
}

#[test]
fn both_copy_operators_work_after_last_mutable_loan_use() {
    let deep = include_str!("fixtures/pass/field-loan-nll-copy-after-last-mut-use.atto");
    assert_eq!(deep.matches("copy!! original").count(), 1);
    let shallow = deep.replace("copy!! original", "copy! original");
    for source in [deep, shallow.as_str()] {
        execute(source);
    }
}
