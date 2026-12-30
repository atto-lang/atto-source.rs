'use strict';
const fs = require('node:fs');
const assert = require('node:assert/strict');

// Only compiler-produced ESM is passed here by the Rust integration test.
// This checks the observable scalar ABI, not JS host-runtime allocations.
async function execute(source) {
    const mod = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));
    assert.deepEqual(Object.keys(mod).sort(), ['actorNames', 'instantiate']);
    assert.deepEqual(mod.actorNames, []);
    const instance = mod.instantiate(Object.freeze({}));
    assert.deepEqual(Object.keys(instance.exports).sort(), ['main', 'panic_code']);
    const {main, panic_code} = instance.exports;
    assert.equal(typeof main, 'function');
    assert.equal(panic_code.value, 0);
    let result;
    try { result = main(); }
    catch (error) {
        if (error instanceof Error && error.message === 'E_PANIC:1' && panic_code.value === 1) return 'trap:1';
        throw error;
    }
    assert.equal(typeof result, 'bigint');
    assert.equal(panic_code.value, 0);
    return String(result);
}
async function run() {
    if (!process.argv.includes('--self-test')) {
        process.stdout.write(await execute(fs.readFileSync(0, 'utf8')));
        return;
    }
    const module = (body, extra = '') => `export const actorNames=Object.freeze([]); export function instantiate(){const panic_code={value:0};function main(){${body}}return {exports:{main,panic_code${extra}}}}`;
    assert.equal(await execute(module('return 42n;')), '42');
    assert.equal(await execute(module("panic_code.value=1;throw Error('E_PANIC:1');")), 'trap:1');
    await assert.rejects(execute(module('return 42;')));
    await assert.rejects(execute(module("throw Error('E_PANIC:1');")));
    await assert.rejects(execute(module("panic_code.value=1;throw Error('different');")));
    await assert.rejects(execute(module('panic_code.value=1;return 42n;')));
    await assert.rejects(execute(module('return 42n;', ',memory:{}')));
    console.log('METADATA_ESM_GATE_SELF_TEST positive=2 negative=5');
}
run().catch(error => { console.error(error); process.exitCode=1; });
