import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const {instance}=await WebAssembly.instantiate(readFileSync(new URL('./reference.wasm',import.meta.url)),{});
const {checked_reassoc,checked_reassoc_value}=instance.exports;
const cases=JSON.parse(readFileSync(new URL('./cases.json',import.meta.url),'utf8'));
let checks=0;
for(const [a,b,c,r,status,value] of cases){
  assert.equal(checked_reassoc(BigInt(a),BigInt(b),BigInt(c),r),status);
  assert.equal(checked_reassoc_value(BigInt(a),BigInt(b),BigInt(c),r),BigInt(value));
  checks+=2;
}
console.log(JSON.stringify({wasm_orders:cases.length,wasm_assertions:checks}));
