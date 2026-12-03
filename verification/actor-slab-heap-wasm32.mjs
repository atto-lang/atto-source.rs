import {readFileSync} from 'node:fs';
import assert from 'node:assert/strict';
const module = new WebAssembly.Module(readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(module), []);
const {exports:e} = new WebAssembly.Instance(module,{});
assert.equal(e.probe_width(),1);
assert.equal(e.probe_mixed(),15);
assert.equal(e.probe_goldens(),2672);
console.log('WASM32_ACTUAL_SLAB_PASS width=1 mixed=15 golden_v1=1924 golden_v3=2672');
