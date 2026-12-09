//! Experimental standalone source-identity constant artifact.
//! Not the ordinary browser main ABI or general AttoLang Uuid lowering.
//! Wasm SIMD v128 carries the exact 16 canonical bytes.
use crate::trace_source_identity::Admission;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceUuidLiteral([u8; 16]);

#[derive(Debug, PartialEq, Eq)]
pub struct TraceUuidArtifact {
    literal: TraceUuidLiteral,
    wasm: Vec<u8>,
}

impl TraceUuidLiteral {
    pub fn bytes(&self) -> &[u8; 16] { &self.0 }
}

impl TraceUuidArtifact {
    pub fn literal(&self) -> TraceUuidLiteral { self.literal }
    pub fn wasm(&self) -> &[u8] { &self.wasm }

    pub(crate) fn from_admission(admission: Admission) -> Self {
        let id = match admission {
            Admission::Inserted(id) | Admission::Replay(id) => id,
        };
        Self { literal: TraceUuidLiteral(id), wasm: emit_literal(id) }
    }
}

// No imports, memory, allocation or hashing in the emitted guest.
fn emit_literal(id: [u8; 16]) -> Vec<u8> {
    use crate::wasm::{name, section, uleb};
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    section(&mut out, 1, vec![1, 0x60, 0, 1, 0x7b]);
    section(&mut out, 3, vec![1, 0]);
    let mut exports = vec![1];
    name(&mut exports, "uuid_value");
    exports.extend_from_slice(&[0,0]);
    section(&mut out, 7, exports);
    let mut body = vec![0, 0xfd, 0x0c];
    body.extend_from_slice(&id);
    body.push(0x0b);
    let mut code = vec![1];
    uleb(&mut code, body.len() as u64);
    code.extend(body);
    section(&mut out, 10, code);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[test]
    fn execute_rust_emitted_uuid_artifacts_through_wasm_consumer() {
        const JS: &str = r#"
const assert=require('node:assert/strict');
const input=require('node:fs').readFileSync(0);
const consumer=Buffer.from('0061736d010000000108026000017b60000002160107666978747572650a757569645f76616c7565000003020101050401010101071002066d656d6f727902000372756e00010a0c010a0041001000fd0b04000b','hex');
const cm=new WebAssembly.Module(consumer);
assert.equal(input.length,4097*75);
for(let i=0;i<input.length;i+=75){
  const expected=input.subarray(i,i+16), bytes=input.subarray(i+16,i+75);
  assert(WebAssembly.validate(bytes));
  const m=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(m),[]);
  assert.deepEqual(WebAssembly.Module.exports(m),[{name:'uuid_value',kind:'function'}]);
  const p=new WebAssembly.Instance(m,{});
  const c=new WebAssembly.Instance(cm,{fixture:p.exports});
  for(let j=0;j<2;j++){
    new Uint8Array(c.exports.memory.buffer).fill(255,0,16);
    c.exports.run();
    assert.deepEqual(Buffer.from(c.exports.memory.buffer,0,16),expected);
  }
}
"#;
        let mut child=Command::new("node").args(["-e",JS]).stdin(Stdio::piped())
            .spawn().expect("Node required for UUID artifact execution");
        let mut input=child.stdin.take().unwrap();
        let golden = [0x80,0xc2,0x05,0x39,0xe7,0xe3,0x8d,0xc8,
                      0xa9,0xe1,0xe2,0xbf,0x33,0x20,0xbc,0x9c];
        input.write_all(&golden).unwrap();
        input.write_all(&emit_literal(golden)).unwrap();
        for i in 0..4096u32 {
            let digest=crate::sha256::sha256(&i.to_be_bytes());
            let mut v=[0u8;16]; v.copy_from_slice(&digest[..16]);
            v[6]=(v[6]&15)|128; v[8]=(v[8]&63)|128;
            input.write_all(&v).unwrap();
            input.write_all(&emit_literal(v)).unwrap();
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}


/// Nominal UUID operands in the closed profile; no integer/string
/// conversion, reference representation or implicit heap storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UuidOperand { Literal([u8;16]), Local(u32) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UuidReturn {
    Value(UuidOperand),
    Equal { left: UuidOperand, right: UuidOperand, negate: bool },
}

pub(crate) struct CheckedUuidProgram {
    pub params: u32,
    pub bindings: Vec<UuidOperand>,
    pub result: UuidReturn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UuidResultType { Uuid, Bool }

#[derive(Debug, PartialEq, Eq)]
pub struct TraceUuidProgramArtifact {
    wasm: Vec<u8>,
    parameters: u32,
    result: UuidResultType,
}
impl TraceUuidProgramArtifact {
    pub fn wasm(&self) -> &[u8] { &self.wasm }
    pub fn parameters(&self) -> u32 { self.parameters }
    pub fn result_type(&self) -> UuidResultType { self.result }
}

pub(crate) fn emit_checked_uuid_program(p: CheckedUuidProgram) -> Option<TraceUuidProgramArtifact> {
    use crate::wasm::{name, section, uleb};
    if p.params > 16 || p.bindings.len() > 256 { return None; }
    fn operand(out: &mut Vec<u8>, value: UuidOperand, initialized: u32) -> Option<()> {
        match value {
            UuidOperand::Literal(bytes) => { out.extend_from_slice(&[0xfd,0x0c]); out.extend_from_slice(&bytes); }
            UuidOperand::Local(index) if index < initialized => { out.push(0x20); uleb(out,index as u64); }
            UuidOperand::Local(_) => return None,
        }
        Some(())
    }
    let mut body = Vec::new();
    if p.bindings.is_empty() { body.push(0); } else {
        body.push(1); uleb(&mut body,p.bindings.len() as u64); body.push(0x7b);
    }
    let mut initialized = p.params;
    for value in p.bindings {
        operand(&mut body,value,initialized)?;
        body.push(0x21); uleb(&mut body,initialized as u64);
        initialized += 1;
    }
    let result = match p.result {
        UuidReturn::Value(value) => { operand(&mut body,value,initialized)?; UuidResultType::Uuid }
        UuidReturn::Equal { left,right,negate } => {
            operand(&mut body,left,initialized)?; operand(&mut body,right,initialized)?;
            body.extend_from_slice(&[0xfd,0x23,0xfd,0x63]); // i8x16.eq; i8x16.all_true
            if negate { body.push(0x45); }
            UuidResultType::Bool
        }
    };
    body.push(0x0b);
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    let mut ty = vec![1,0x60];
    uleb(&mut ty,p.params as u64);
    ty.extend(std::iter::repeat(0x7b).take(p.params as usize));
    ty.extend_from_slice(&[1,if result == UuidResultType::Uuid {0x7b} else {0x7f}]);
    section(&mut out,1,ty); section(&mut out,3,vec![1,0]);
    let mut exports = vec![1]; name(&mut exports,"uuid_main"); exports.extend_from_slice(&[0,0]);
    section(&mut out,7,exports);
    let mut code = vec![1]; uleb(&mut code,body.len() as u64); code.extend(body); section(&mut out,10,code);
    Some(TraceUuidProgramArtifact { wasm: out, parameters:p.params, result })
}

#[cfg(test)]
mod typed_profile_tests {
    use super::*;
    use crate::lexer::source_snapshot::SourceSnapshot;
    use crate::parser::Parser;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn compile(body: &str) -> Result<TraceUuidProgramArtifact,crate::diag::Diagnostic> {
        let source=format!("import namespace trace from \"core.trace\";\n{body}");
        let snapshot=SourceSnapshot::lex(&source)?;
        Parser::compile_trace_uuid_program(&snapshot,"pkg","main.atto","main()")
    }

    #[test]
    fn compile_checked_uuid_values_and_reject_invalid_source() {
        let source=r#"pub fnc main(): bool {
          const Uuid a = expand! trace.gen_trace_id(const "failed");
          const Uuid b = a;
          return a == b;
        }"#;
        let a=compile(source).unwrap();
        assert_eq!(a,compile(source).unwrap());
        assert_eq!(a.result_type(),UuidResultType::Bool);
        assert_eq!(a.parameters(),0);
        let mut child=Command::new("node").args(["-e",r#"
const assert=require('node:assert/strict');
const b=require('node:fs').readFileSync(0);
const m=new WebAssembly.Module(b);
assert.deepEqual(WebAssembly.Module.imports(m),[]);
assert.deepEqual(WebAssembly.Module.exports(m),[{name:'uuid_main',kind:'function'}]);
assert.equal(new WebAssembly.Instance(m,{}).exports.uuid_main(),1);
"#]).stdin(Stdio::piped()).spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(a.wasm()).unwrap();
        assert!(child.wait().unwrap().success());
        for bad in [
            "pub fnc main(): Uuid { const Uuid a = 42; return a; }",
            "pub fnc main(): Uuid { const Uuid a = a; return a; }",
            "pub fnc main(): Uuid { return x; }",
            "pub fnc main(Uuid a): bool { return a; }",
            "pub fnc main(Uuid a): Uuid { return a == a; }",
            "pub fnc main(int a): Uuid { return a; }",
            "pub fnc main(Uuid a, Uuid a): Uuid { return a; }",
            "pub fnc main(Uuid trace): Uuid { return trace; }",
            "pub fnc main(Uuid a): Uuid { const Uuid a = a; return a; }",
            "pub fnc main(Uuid a): Uuid { const Uuid b = a; return a; } fnc other(): int { return 1; }",
            r#"pub fnc main(): bool {
                const Uuid a = expand! trace.gen_trace_id(const "same");
                const Uuid b = expand! trace.gen_trace_id(const "same");
                return a == b;
            }"#,
        ] { assert!(compile(bad).is_err(),"{bad}"); }
        // Two distinct coordinate sites must not collapse merely because
        // the macro name and arguments are identical.
        assert!(compile("pub fnc main(): bool { const Uuid a = expand! trace.gen_trace_id(); const Uuid b = expand! trace.gen_trace_id(); return a != b; }").is_ok());
        let bad=CheckedUuidProgram { params:0,bindings:vec![UuidOperand::Local(0)],
            result:UuidReturn::Value(UuidOperand::Local(0)) };
        assert!(emit_checked_uuid_program(bad).is_none());
    }

    #[test]
    fn execute_checked_uuid_parameter_local_and_comparison_profiles() {
        const JS: &str=r#"
const assert=require('node:assert/strict'),crypto=require('node:crypto');
const input=require('node:fs').readFileSync(0);
const value='0061736d01000000010a0260027b7b017b600000021501076669787475726509757569645f6d61696e000003020101050401010101071002066d656d6f727902000372756e00010a1801160041204100fd0004004110fd0004001000fd0b04000b';
const bool='0061736d01000000010b0260027b7b017f6000017f021501076669787475726509757569645f6d61696e000003020101050401010101071002066d656d6f727902000372756e00010a120110004100fd0004004110fd00040010000b';
let off=0;
const adapters=[value,bool,bool].map(hex=>{
  const n=input.readUInt32LE(off);off+=4;
  const bytes=input.subarray(off,off+n);off+=n;
  assert(WebAssembly.validate(bytes));
  const m=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(m),[]);
  assert.deepEqual(WebAssembly.Module.exports(m),[{name:'uuid_main',kind:'function'}]);
  return new WebAssembly.Instance(new WebAssembly.Module(Buffer.from(hex,'hex')),
    {fixture:new WebAssembly.Instance(m,{}).exports}).exports;
});
assert.equal(off,input.length);
let checks=0;
function check(a,b){
  for(let i=0;i<3;i++){
    const c=adapters[i],mem=new Uint8Array(c.memory.buffer);
    mem.set(a,0);mem.set(b,16);mem.fill(255,32,48);
    const result=c.run();
    if(i===0)assert.deepEqual(Buffer.from(mem.slice(32,48)),a);
    else assert.equal(result,Number(i===1?a.equals(b):!a.equals(b)));
    checks++;
  }
}
const zero=Buffer.alloc(16);check(zero,zero);
for(let i=0;i<128;i++){
  const a=Buffer.alloc(16);a[i>>3]=1<<(i&7);
  check(a,zero);check(zero,a);check(a,a);
}
for(let i=0;i<4096;i++){
  const a=crypto.createHash('sha256').update('fixture:'+i).digest().subarray(0,16);
  const b=i%2===0?Buffer.from(a):crypto.createHash('sha256').update('other:'+i).digest().subarray(0,16);
  check(a,b);
}
assert.equal(checks,13443);
"#;
        let mut child=Command::new("node").args(["-e",JS]).stdin(Stdio::piped())
            .spawn().expect("Node required");
        let mut input=child.stdin.take().unwrap();
        for (ty,ret) in [("Uuid","v129"),("bool","v129 == b"),("bool","v129 != b")] {
            let mut source=format!("pub fnc main(Uuid a, Uuid b): {ty} {{");
            for i in 0..130 {
                let from=if i==0 {"a".to_owned()} else {format!("v{}",i-1)};
                source.push_str(&format!("const Uuid v{i} = {from};"));
            }
            source.push_str(&format!("return {ret}; }}"));
            let artifact=compile(&source).unwrap();
            assert_eq!(artifact.parameters(),2);
            input.write_all(&(artifact.wasm().len() as u32).to_le_bytes()).unwrap();
            input.write_all(artifact.wasm()).unwrap();
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}
