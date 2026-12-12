import assert from 'node:assert/strict';
import {verifyGuest} from './dynamic-mul.mjs';
// Hand-authored minimal modules; explicitly NOT compiler-generated guests.
const section=(id,x)=>[id,x.length,...x];
const name=s=>[s.length,...Buffer.from(s)];
function guest(body,initial=0){
 return Uint8Array.from([0,97,115,109,1,0,0,0,
  ...section(1,[1,0x60,0,1,0x7e]),...section(3,[1,0]),
  ...section(6,[1,0x7f,1,0x41,initial,0x0b]),
  ...section(7,[2,...name('main'),0,0,...name('panic_code'),3,0]),
  ...section(10,[1,body.length+2,0,...body,0x0b])]);
}
const good=guest([0x42,42]);
const overflow=guest([0x41,1,0x24,0,0]);
verifyGuest(good,'42');verifyGuest(overflow,null);
assert.throws(()=>verifyGuest(good,'43'));
assert.throws(()=>verifyGuest(good,null));
assert.throws(()=>verifyGuest(guest([0],0),null));
assert.throws(()=>verifyGuest(guest([0x41,2,0x24,0,0]),null));
assert.throws(()=>verifyGuest(guest([0x42,42],1),'42'));
assert.throws(()=>verifyGuest(Uint8Array.of(0),null));
console.log('HOST_CONTROL_ONLY: 2 positive + 6 negative handwritten Wasm controls passed');
