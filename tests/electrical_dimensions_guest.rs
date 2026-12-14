//! Shared electrical-dimensions-v1 actual emitted Wasm guest tests.
use atto_compiler::compile;
use std::{io::Write, process::{Command, Stdio}};

#[test]
fn electrical_dimensions_actual_guests() {
    let mut ids=std::collections::BTreeSet::new();
    let mut counts=[0usize;3];
    for line in include_str!("fixtures/electrical-dimensions-v1.tsv").lines().filter(|x| !x.starts_with('#')) {
        let row:Vec<_>=line.split('\t').collect();
        assert_eq!(row.len(),4);
        let (id,kind,expected,source)=(row[0],row[1],row[2],row[3]);
        assert!(ids.insert(id),"duplicate case {id}");
        if kind=="diagnostic" {
            counts[1]+=1;
            assert_eq!(compile(source).unwrap_err().code,expected,"{id}");
            continue;
        }
        let (mode,panic_code)=match kind {
            "value"=>{counts[0]+=1;(expected,"0")},
            "arithmeticFailure"=>{counts[2]+=1;("trap",match expected {
                "divisionByZero"=>"2","integerOverflow"=>"1",_=>panic!("unknown trap {expected}")})},
            _=>panic!("unknown kind {kind}")
        };
        let bytes=compile(source).unwrap_or_else(|e|panic!("{id}: {e}"));
        let mut child=Command::new("node").args(["-e",r#"
const assert=require('node:assert/strict');
const module_=new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(module_),[]);
const guest=new WebAssembly.Instance(module_).exports;
assert.equal(guest.panic_code.value,0);
if(process.argv[1]==='trap')assert.throws(()=>guest.main(),WebAssembly.RuntimeError);
else assert.equal(guest.main(),BigInt(process.argv[1]));
assert.equal(guest.panic_code.value,Number(process.argv[2]));
"#,"--",mode,panic_code]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("real Wasm engine");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result=child.wait_with_output().unwrap();
        assert!(result.status.success(),"{id}: {result:?}");
    }
    assert_eq!(ids.len(),27);
    assert_eq!(counts,[17,8,2]);
}
