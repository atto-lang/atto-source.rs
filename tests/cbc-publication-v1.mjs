// Run under an outer timeout. Only the closed scalar controls below are admitted.
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import assert from 'node:assert/strict';
import test from 'node:test';

const bytes = readFileSync(process.argv[2] ?? 'target/wasm32-unknown-unknown/release/atto_compiler.wasm');
console.log('compiler_sha256', createHash('sha256').update(bytes).digest('hex'));
const compiler = new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(compiler), []);

for (const early of [false, true]) {
  test(early ? 'reject dispatch before publication' : 'execute dispatch after publication', () => {
    const source = Buffer.from(`define class Meter as
    pub let int number = 0;
    constructor(int n) {
        ${early ? 'self.sample();' : '// self.sample();'}
        self.number = n;
    }
    pub sample(): int { return self.number; }
end
pub fnc main(): int {
    val meter = new Meter(42);
    return meter.sample();
}
`);
    console.log('source_sha256', createHash('sha256').update(source).digest('hex'));
    const {exports:api} = new WebAssembly.Instance(compiler);
    assert.equal(api.abi_version(), 2);
    assert.ok(source.length <= api.input_capacity());
    new Uint8Array(api.memory.buffer,api.input_ptr(),source.length).set(source);
    const status = api.compile(source.length);
    if (status !== 0) {
      assert.equal(api.result_length(),0);
      const memory = new Uint8Array(api.memory.buffer);
      const start = api.error_ptr(), end = memory.indexOf(0,start);
      assert.ok(end > start);
      const error = new TextDecoder('utf8',{fatal:true}).decode(memory.subarray(start,end));
      assert.ok(early,error);
      assert.match(error,/^E_OWNERSHIP:/);
      return;
    }
    assert.ok(!early,'early dispatch emitted a guest');
    const guest = new WebAssembly.Module(new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()));
    const imports = Object.create(null);
    for (const {module,name,kind} of WebAssembly.Module.imports(guest)) {
      assert.equal(kind,'function');
      (imports[module] ??= Object.create(null))[name] = () => { throw Error(name); };
    }
    const {exports:g} = new WebAssembly.Instance(guest,imports);
    assert.equal(Number(g.main()),42);
    assert.equal(Number(g.panic_code.value),0);
  });
}
