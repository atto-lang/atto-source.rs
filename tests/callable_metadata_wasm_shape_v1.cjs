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
    const result = instance.exports.main();
    if (typeof result !== 'bigint') throw Error('unexpected main result type');
    return result;
}

if (process.argv.includes('--self-test')) {
    const header = [0,97,115,109,1,0,0,0];
    const type = [1,5,1,0x60,0,1,0x7e];
    const func = [3,2,1,0];
    const exp = [7,8,1,4,109,97,105,110,0,0];
    const code = [10,6,1,4,0,0x42,42,0x0b];
    const module = (...sections) => Uint8Array.from([...header,...type,...func,...sections.flat(),...exp,...code]);
    const plain = module();
    const memory = module([5,3,1,0,1]);
    const table = module([4,4,1,0x70,0,1]);
    assert.equal(execute(plain),42n);
    for (const b of [memory,table]) {
        assert(WebAssembly.validate(b));
        assert.throws(() => execute(b),/unexpected table or memory section/);
    }
    assert.throws(() => execute(plain.subarray(0,plain.length-1)),/invalid wasm/);
    console.log('METADATA_WASM_SHAPE_SELF_TEST positive=1 negative=3');
} else {
    process.stdout.write(String(execute(fs.readFileSync(0))));
}
