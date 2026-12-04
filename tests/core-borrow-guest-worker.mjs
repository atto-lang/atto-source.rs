import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]);
assert.ok(WebAssembly.validate(bytes),'invalid Wasm');
const mod=new WebAssembly.Module(bytes);
const allowed=new Set(['print_i64','print_bool','print_f64','print_str','print_newline','actor_spawn','actor_send','state_register','state_enter','state_leave']);
const imports={atto:Object.create(null)};
for(const item of WebAssembly.Module.imports(mod)){
  assert.equal(item.module,'atto','unapproved import module');
  assert.equal(item.kind,'function','unapproved import kind');
  assert.ok(allowed.has(item.name),'unapproved import name');
  imports.atto[item.name]=()=>{throw Error('unexpected host effect');};
}
const instance=new WebAssembly.Instance(mod,imports);
assert.equal(typeof instance.exports.main,'function','missing guest main');
assert.equal(instance.exports.main(),42n,'incorrect guest exit');
assert.ok(instance.exports.panic_code instanceof WebAssembly.Global,'missing panic global');
assert.equal(instance.exports.panic_code.value,0,'unexpected guest panic');
process.stdout.write('CORE_BORROW_GUEST_EXIT_42\n');
