import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {executeBorrowGuest} from './core-borrow-guest-execution.mjs';
// Hand-assembled synthetic modules, not compiler outputs or parity evidence.
const str=s=>[s.length,...Buffer.from(s)];
const section=(id,payload)=>[id,payload.length,...payload];
function moduleBytes({body=[0x42,42,0x0b],panic=0,omitPanic=false,importName=null,callImport=false}={}){
  const types=section(1,[2,0x60,0,1,0x7e,0x60,0,0]);
  const imports=importName?section(2,[1,...str('atto'),...str(importName),0,1]):[];
  const funcs=section(3,[1,0]);
  const globals=section(6,[1,0x7f,1,0x41,panic,0x0b]);
  const exports=section(7,[omitPanic?1:2,...str('main'),0,importName?1:0,...(omitPanic?[]:[...str('panic_code'),3,0])]);
  const code=[0,...(callImport?[0x10,0]:[]),...body];
  return Buffer.from([0,97,115,109,1,0,0,0,...types,...imports,...funcs,...globals,...exports,...section(10,[1,code.length,...code])]);
}
function withGuest(bytes,fn){
  const dir=mkdtempSync(join(tmpdir(),'atto-guest-boundary-'));
  try{const path=join(dir,'guest.wasm');writeFileSync(path,bytes);return fn(path);}finally{rmSync(dir,{recursive:true,force:true});}
}
test('executes real synthetic Wasm exit 42',()=>withGuest(moduleBytes(),p=>executeBorrowGuest(p)));
test('rejects wrong exit',()=>withGuest(moduleBytes({body:[0x42,41,0x0b]}),p=>assert.throws(()=>executeBorrowGuest(p),/incorrect guest exit/)));
test('rejects nonzero panic',()=>withGuest(moduleBytes({panic:1}),p=>assert.throws(()=>executeBorrowGuest(p),/unexpected guest panic/)));
test('rejects missing panic global',()=>withGuest(moduleBytes({omitPanic:true}),p=>assert.throws(()=>executeBorrowGuest(p),/missing panic global/)));
test('rejects invalid Wasm',()=>withGuest(Buffer.from([0]),p=>assert.throws(()=>executeBorrowGuest(p),/invalid Wasm/)));
test('rejects unapproved import',()=>withGuest(moduleBytes({importName:'untrusted'}),p=>assert.throws(()=>executeBorrowGuest(p),/unapproved import name/)));
test('denies invocation of allowed host symbol',()=>withGuest(moduleBytes({importName:'print_i64',callImport:true}),p=>assert.throws(()=>executeBorrowGuest(p),/unexpected host effect/)));
test('rejects trapping guest',()=>withGuest(moduleBytes({body:[0x00,0x0b]}),p=>assert.throws(()=>executeBorrowGuest(p),/unreachable/)));
test('kills infinite guest loop',()=>withGuest(moduleBytes({body:[0x03,0x40,0x0c,0,0x0b,0x42,42,0x0b]}),p=>assert.throws(()=>executeBorrowGuest(p,500),e=>e.code==='ETIMEDOUT')));
test('rejects invalid timeout',()=>assert.throws(()=>executeBorrowGuest('unused',0),/invalid guest timeout/));
