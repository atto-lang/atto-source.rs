// Exact compiler-generated Wasm synthetic host, not production runtime or CONTROL.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const mod = new WebAssembly.Module(readFileSync(process.argv[2]));
const custom = WebAssembly.Module.customSections(mod, 'atto.actor_enum_local.v1');
assert.equal(custom.length, 1);
const bytes = new Uint8Array(custom[0]);
// Fixture has one actor, family index 1, two tags. All fields are single-byte ULEB.
assert.deepEqual([...bytes], [1,1,2]);
const imports=WebAssembly.Module.imports(mod).map(i=>i.module+'.'+i.name).sort();
assert.deepEqual(imports, ['atto.actor_send_enum_v1','atto.actor_spawn_enum_v1','atto.print_i64','atto.print_newline']);
assert.ok(!WebAssembly.Module.exports(mod).some(e=>e.name==='actor_receive'));
let out='', id=0;
const live=new Map();
const low=1n<<32n;
const host={
  print_i64:v=>{out+=String(v)},
  print_newline:()=>{out+='\n'},
  actor_spawn_enum_v1:type=>{
    assert.equal(type,0);
    const instance=new WebAssembly.Instance(mod,{atto:host});
    instance.exports.actor_init(type);
    live.set(++id,{instance,type,sequence:0n});
    return id;
  },
  actor_send_enum_v1:(ref,word)=>{
    const a=live.get(ref);
    assert.ok(a);
    assert.ok(word>=low&&word<low+2n);
    a.instance.exports.actor_receive_enum_v1(a.type,word,a.sequence++);
  }
};
const root=new WebAssembly.Instance(mod,{atto:host});
assert.equal(root.exports.main(),0n);
assert.equal(out,'41\n42\n');
const a=live.get(1);
for(const [word,seq] of [[0n,2n],[1n,2n],[low+2n,2n],[-1n,2n],[2n<<32n,2n],[low,-1n]]) {
  const before=out;
  assert.throws(()=>a.instance.exports.actor_receive_enum_v1(0,word,seq),WebAssembly.RuntimeError);
  assert.equal(out,before);
}
a.instance.exports.actor_receive_enum_v1(0,low,2n);
assert.equal(out,'41\n42\n41\n');
console.log('PASS: compiled nominal enum DATA and foreign-family/tag/sequence rejection; no CONTROL or production claim');
