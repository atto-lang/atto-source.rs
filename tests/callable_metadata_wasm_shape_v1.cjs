'use strict';
const fs = require('node:fs');
const assert = require('node:assert/strict');

// Validate before inspecting section framing. This is a narrow module-shape
// check, not a general Wasm parser or proof of zero host-runtime allocation.
function execute(bytes) {
    if (!WebAssembly.validate(bytes)) throw Error('invalid wasm');
    const mod = new WebAssembly.Module(bytes);
    if (WebAssembly.Module.imports(mod).length !== 0) throw Error('unexpected imports');
    for (let p = 8; p < bytes.length;) {
        const id = bytes[p++];
        let size = 0, shift = 0, terminated = false;
        for (let n = 0; n < 5 && p < bytes.length; n++) {
            const b = bytes[p++];
            size += (b & 127) * 2 ** shift;
            if ((b & 128) === 0) { terminated = true; break; }
            shift += 7;
        }
        if (!terminated || size > 0xffffffff || size > bytes.length - p) throw Error('invalid section framing');
        if (id === 4 || id === 5) throw Error('unexpected table or memory section');
        p += size;
    }
    const instance = new WebAssembly.Instance(mod, {});
    assert.deepEqual(Object.keys(instance.exports).sort(), ['main', 'panic_code']);
    const {main, panic_code} = instance.exports;
    assert.equal(typeof main, 'function');
    assert(panic_code instanceof WebAssembly.Global);
    assert.equal(panic_code.value, 0);
    let result;
    try { result = main(); }
    catch (error) {
        if (error instanceof WebAssembly.RuntimeError && panic_code.value === 1) return 'trap:1';
        throw error;
    }
    assert.equal(typeof result, 'bigint');
    assert.equal(panic_code.value, 0);
    return String(result);
}

if (process.argv.includes('--self-test')) {
    const header = [0,97,115,109,1,0,0,0];
    const type = [1,5,1,0x60,0,1,0x7e];
    const func = [3,2,1,0];
    const global = [6,6,1,0x7f,1,0x41,0,0x0b];
    const exp = [7,21,2,4,109,97,105,110,0,0,10,112,97,110,105,99,95,99,111,100,101,3,0];
    const module = (body, ...sections) => {
        const code = [10,body.length+2,1,body.length,...body];
        return Uint8Array.from([...header,...type,...func,...sections.flat(),...global,...exp,...code]);
    };
    const normal = [0,0x42,42,0x0b];
    const plain = module(normal);
    const memory = module(normal,[5,3,1,0,1]);
    const table = module(normal,[4,4,1,0x70,0,1]);
    const trap = module([0,0x41,1,0x24,0,0,0x0b]);
    const uncoded = module([0,0,0x0b]);
    const stale = module([0,0x41,1,0x24,0,0x42,42,0x0b]);
    assert.equal(execute(plain),'42');
    assert.equal(execute(trap),'trap:1');
    for (const b of [memory,table]) {
        assert(WebAssembly.validate(b));
        assert.throws(() => execute(b),/unexpected table or memory section/);
    }
    assert.throws(() => execute(plain.subarray(0,plain.length-1)),/invalid wasm/);
    assert.throws(() => execute(uncoded),WebAssembly.RuntimeError);
    assert.throws(() => execute(stale),assert.AssertionError);
    console.log('METADATA_WASM_SHAPE_SELF_TEST positive=2 negative=5');
} else {
    process.stdout.write(execute(fs.readFileSync(0)));
}
