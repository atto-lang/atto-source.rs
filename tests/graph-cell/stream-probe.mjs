import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {verifyGraphCell} from './graph-cell-oracle.mjs';
const bytes=readFileSync(process.argv[2]);
const module=new WebAssembly.Module(bytes);
const allowed=new Set(['print_i64','print_newline']);
for(const item of WebAssembly.Module.imports(module)){
 assert.equal(item.module,'atto');assert.equal(item.kind,'function');assert.ok(allowed.has(item.name),item.name);
}
const values=new Int16Array(2097152+16);let count=0,lines=0;
const instance=new WebAssembly.Instance(module,{atto:{
 print_i64(value){assert.equal(typeof value,'bigint');assert.ok(value>=-129n&&value<=127n);assert.ok(count<values.length);assert.equal(lines,count);values[count++]=Number(value);},
 print_newline(){assert.equal(count,lines+1);lines++;}
}});
assert.equal(instance.exports.main(),0n);assert.equal(instance.exports.panic_code.value,0);
assert.equal(count,values.length);assert.equal(lines,count);
let pos=0;const result=verifyGraphCell(()=>BigInt(values[pos++]));
assert.equal(pos,count);assert.deepEqual(result,{binaryInputs:65536,cells:2097152,rejected:16});
console.log('ATTO_GRAPH_STREAM_PASS',JSON.stringify(result));
