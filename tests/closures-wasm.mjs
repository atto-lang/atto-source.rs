// Actual Rust-to-Wasm compiler and guest execution; not JS source evaluation.
// Requires the exact compiler built by this checkout and a native attoc binary.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';

const wasm = readFileSync('target/wasm32-unknown-unknown/release/atto_compiler.wasm');
assert.ok(WebAssembly.validate(wasm), 'actual Wasm compiler artifact');
const module = new WebAssembly.Module(wasm);
assert.deepEqual(WebAssembly.Module.imports(module), [], 'Wasm compiler is isolated');
const api = new WebAssembly.Instance(module, {}).exports;
assert.equal(api.abi_version(), 2);
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf8', { fatal: true });

function compile(src) {
  const text = encoder.encode(src);
  assert.ok(text.length <= api.input_capacity(), 'source within ABI cap');
  new Uint8Array(api.memory.buffer, api.input_ptr(), text.length).set(text);
  const rc = api.compile(text.length);
  if (rc !== 0) {
    assert.equal(api.result_length(), 0, 'rejected source must not publish Wasm');
    const memory = new Uint8Array(api.memory.buffer);
    let end = api.error_ptr();
    while (memory[end]) end++;
    return {
      ok: false,
      error: decoder.decode(memory.subarray(api.error_ptr(), end)),
      line: api.error_line_number(),
      col: api.error_column_number()
    };
  }
  const guest = new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length()).slice();
  assert.ok(WebAssembly.validate(guest));
  return {ok: true, guest};
}
const hash = bytes => createHash('sha256').update(bytes).digest('hex');

 // Independent binary section walk: do not confuse absence of an exported
 // memory with absence of memory itself. WebAssembly.validate already passed.
 function hasMemorySection(bytes) {
   let i=8;
   const readU32=()=>{
     let n=0,shift=0;
     for(let j=0;j<5;j++){
       assert.ok(i<bytes.length,'truncated section length');
       const b=bytes[i++];
       n+=(b&127)*2**shift;
       if(!(b&128)){assert.ok(n<=0xffffffff);return n;}
       shift+=7;
     }
     throw Error('oversized section length');
   };
   while(i<bytes.length){
     const id=bytes[i++],length=readU32();
     assert.ok(length<=bytes.length-i,'section outside module');
     if(id===5)return true;
     i+=length;
   }
   return false;
 }

const passes = [
  'lambda-direct-capture-val',
  'lambda-direct-capture-param',
  'closure-lambda-functor-direct-profile',
  'closure-escape-independent-factories',
  'closure-escape-two-captures',
  'closure-escape-reuse-instance'
];
for (const name of passes) {
  const path = 'tests/fixtures/pass/' + name + '.atto';
  const source = readFileSync(path, 'utf8');
  const got = compile(source);
  assert.equal(got.ok, true, name + ': ' + got.error);
  const native = execFileSync('target/release/attoc', [path], {maxBuffer: 1024 * 1024});
  assert.equal(hash(got.guest), hash(native), name + ': exact native / wasm32 compiler byte parity');
  const guestModule = new WebAssembly.Module(got.guest);
  assert.deepEqual(WebAssembly.Module.imports(guestModule), [], 'no guest host imports');
  assert.equal(new WebAssembly.Instance(guestModule, {}).exports.main(), 42n, name);
  if (name.startsWith('closure-escape-')) {
    assert.ok(!hasMemorySection(got.guest), name + ': memory section present');
    assert.ok(!WebAssembly.Module.exports(guestModule).some(x => x.kind === 'memory'),
      name + ': scalar-replaced returned closure must have no guest linear-memory export');
  }
  console.log('PASS ' + name + ' actual guest 42, native/wasm artifact SHA ' + hash(got.guest));
}
for (const [name, code] of [
  ['lambda-direct-capture-mutable', 'E_CAPTURE'],
  ['lambda-direct-capture-shadow', 'E_CAPTURE'],
  ['lambda-direct-capture-escape', 'E_UNSUPPORTED'],
  ['closure-escape-mutable-param', 'E_CAPTURE'],
  ['closure-escape-unknown-capture', 'E_CAPTURE'],
  ['closure-escape-indirect-parameter', 'E_UNSUPPORTED'],
  ['callable-thin-type-arrow', 'E_SYNTAX'],
  ['closure-escape-two-factories', 'E_UNSUPPORTED'],
  ['closure-escape-forged-reserved-class', 'E_TOKEN'],
  ['closure-escape-field-private', 'E_PRIVATE'],
  ['closure-escape-arg-type', 'E_TYPE'],
  ['closure-escape-use-after-move', 'E_MOVED'],
  ['closure-escape-callable-shadow', 'E_CAPTURE']
]) {
  const source = readFileSync('tests/fixtures/fail/' + name + '.atto', 'utf8');
  const got = compile(source);
  assert.equal(got.ok, false, name + ': must not emit a guest');
  assert.ok(got.error.startsWith(code + ':'), name + ': ' + got.error);
  assert.ok(got.line >= 1 && got.col >= 1, name + ': diagnostic position');
  // The same Wasm compiler instance must remain healthy after the rejection.
  const recovered = compile('pub fnc main(): int {return 42;}');
  assert.equal(recovered.ok, true, name + ': compiler state recovery');
}
console.log('PASS bounded factory-escaped closure and direct callable guest native/wasm parity; unsupported profiles fail closed');

const fallbackSource = 'fnc make_adder(int offset): fnc(int)=>int { return |n| : int -> n+offset; } pub fnc main():int { val value=41; val f=make_adder(1); return f(value); }';
const fallback = compile(fallbackSource);
assert.equal(fallback.ok,true);
const fallbackModule = new WebAssembly.Module(fallback.guest);
assert.ok(WebAssembly.Module.exports(fallbackModule).some(x=>x.kind==='memory'));
assert.equal(new WebAssembly.Instance(fallbackModule,{}).exports.main(),42n);
console.log('PASS heap-backed fallback preserved');
const unusedOverflow = compile('fnc make_adder(int offset,int unused): fnc(int)=>int { return |n| : int -> n+offset; } pub fnc main():int { val f=make_adder(1,9223372036854775807+1); return f(41); }');
assert.equal(unusedOverflow.ok,true);
const overflowModule = new WebAssembly.Module(unusedOverflow.guest);
assert.ok(!WebAssembly.Module.exports(overflowModule).some(x=>x.kind==='memory'));
const overflowInstance = new WebAssembly.Instance(overflowModule,{}).exports;
assert.throws(()=>overflowInstance.main(),WebAssembly.RuntimeError,'unused argument must still evaluate and trap');
console.log('PASS unused argument evaluation preserved');

 // Actual differential execution, not a second evaluator pretending to be a
 // compiler. Inserting one inert scalar binding deliberately forces the
 // existing heap-backed path, while leaving the factory semantics unchanged.
 const factory = 'fnc make_linear(int slope,int bias):fnc(int)=>int {return |n|:int -> n*slope+bias;}';
 function outcome(bytes) {
   const m = new WebAssembly.Module(bytes);
   assert.deepEqual(WebAssembly.Module.imports(m),[]);
   const instance=new WebAssembly.Instance(m,{}).exports;
   try {
     const value=instance.main();
     assert.equal(instance.panic_code.value,0);
     return {value};
   } catch(error) {
     assert.ok(error instanceof WebAssembly.RuntimeError, String(error));
     assert.notEqual(instance.panic_code.value,0);
     return {panic:instance.panic_code.value};
   }
 }
 let compared=0, success=0, traps=0;
 const values=['-9223372036854775808','-17','-1','0','1','19','9223372036854775807'];
 for(let a=0;a<values.length;a++)for(let b=0;b<values.length;b++)for(const input of ['-2','3']){
   const slope=values[a],bias=values[b],other=values[(a+b+3)%values.length];
   const body='val f=make_linear('+slope+','+bias+');val g=make_linear(1,'+other+');return f('+input+')-g(1);';
   const fast=compile(factory+'pub fnc main():int {'+body+'}');
   const slow=compile(factory+'pub fnc main():int {val marker=0;'+body+'}');
   assert.ok(fast.ok,'inline candidate rejected '+fast.error);
   assert.ok(slow.ok,'heap reference rejected '+slow.error);
   assert.equal(hasMemorySection(fast.guest),false);
   assert.equal(hasMemorySection(slow.guest),true);
   const f=outcome(fast.guest),g=outcome(slow.guest);
   assert.deepEqual(f,g,'scalar-replacement mismatch '+body);
   if('value' in f)success++;else traps++;
   compared++;
 }
 assert.equal(compared,98);assert.ok(success>0&&traps>0);
 console.log('INLINE_RETURN_DIFFERENTIAL_PASS cases='+compared+' successful='+success+' checked_traps='+traps);
