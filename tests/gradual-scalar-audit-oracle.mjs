// Independent fixture-specific oracle over actual compiler output. No check elision.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {createHash} from 'node:crypto';
const [sourcePath,cfgPath,reportPath,guestPath,variant,scenario]=process.argv.slice(2);
assert.ok(variant==='right'||variant==='left');
const inputs=new Map([['positive','43'],['zero','0'],['underflow','(0 - 9223372036854775807 - 1)']]);
assert.ok(inputs.has(scenario),'unknown scenario');
const bytes=p=>{const b=fs.readFileSync(p);assert.ok(b.length>0&&b.length<=1048576);return b;};
const hash=b=>createHash('sha256').update(b).digest('hex');
const source=bytes(sourcePath),wire=bytes(cfgPath),guest=bytes(guestPath);
// Bind the label to the exact generated fixture. The CFG may normalize
// comparison operand order, but the two source spellings must both run.
const guard=variant==='right'?'b > 0':'0 < b';
const fixture=`pub fnc guarded(int a,int b): int { if (${guard}) { return b - 1; } else { return b - 1; } }\npub fnc main():int { return guarded(84,${inputs.get(scenario)}); }\n`;
assert.ok(source.equals(Buffer.from(fixture)), 'source variant mismatch');
assert.equal(wire.at(-1),10);
const payload=wire.subarray(0,-1);
const cfg=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(payload));
const report=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes(reportPath)));
assert.equal(cfg.schema,'atto-index-scalar-cfg-v1');
assert.equal(cfg.producer,'atto-source.rs');
assert.equal(cfg.unit,'guarded.atto');
assert.equal(cfg.source_sha256,hash(source));
assert.equal(report.schema,'atto-gradual-scalar-audit-v1');
assert.equal(report.producer,cfg.producer);
assert.equal(report.unit,cfg.unit);
assert.equal(report.source_sha256,cfg.source_sha256);
assert.equal(report.cfg_sha256,hash(payload));
assert.equal(report.guest_sha256,hash(guest));
assert.equal(report.callable,'guarded');
assert.equal(report.policy,'audit_only');
assert.equal(report.evidence,'model_only');
assert.equal(report.analysis.coverage,'scalar_arithmetic_model_only');
const f=cfg.functions.find(f=>f.name==='guarded');
assert.ok(f);
assert.deepEqual(f.params,['int','int']);
assert.equal(f.blocks.length,3);
const entry=f.blocks.find(b=>b.id===f.entry);
assert.ok(entry);
assert.equal(entry.term.op,'branch');
const defs=new Map();
for(const b of f.blocks)for(const o of b.ops){
 assert.ok(!defs.has(o.id));defs.set(o.id,o);
}
const cond=defs.get(entry.term.condition);
assert.ok(cond);
const left=defs.get(cond.left),right=defs.get(cond.right);
assert.ok(left&&right);
const isB=o=>o.op==='Argument'&&o.integer==='1'&&o.type==='int';
const isZero=o=>o.op==='ConstantI64'&&BigInt(o.integer)===0n;
assert.ok((cond.op==='GreaterThanI64'&&isB(left)&&isZero(right))||
          (cond.op==='LessThanI64'&&isZero(left)&&isB(right)));
const expected=[];
for(const [edge,status] of [[entry.term.yes,'model_safe'],[entry.term.no,'unknown']]){
 assert.deepEqual(edge.args,[]);
 const b=f.blocks.find(b=>b.id===edge.target);
 assert.ok(b&&b.id!==entry.id);
 assert.equal(b.term.op,'return');
 assert.deepEqual(b.params,[]);
 const o=defs.get(b.term.value);
 assert.ok(o&&b.ops.includes(o));
 assert.equal(o.op,'CheckedSubtract');
 assert.ok(isB(defs.get(o.left)));
 const one=defs.get(o.right);
 assert.ok(one.op==='ConstantI64'&&BigInt(one.integer)===1n);
 expected.push({block:b.id,value:o.id,op:o.op,left:o.left,right:o.right,
  result:status,disposition:'no_change_requested'});
}
assert.notEqual(entry.term.yes.target,entry.term.no.target);
assert.equal(f.blocks.flatMap(b=>b.ops).filter(o=>o.op.startsWith('Checked')).length,2);
assert.deepEqual([...report.analysis.obligations].sort((a,b)=>a.value-b.value),
 expected.sort((a,b)=>a.value-b.value));
// This independent expectation is nonvacuous: b=1 is safe on yes;
// b=MIN overflows on no. The compiled guest must still return 42.
assert.equal(1n-1n,0n);
assert.ok(-(1n<<63n)-1n<-(1n<<63n));
const {instance}=await WebAssembly.instantiate(guest,{});
assert.ok(instance.exports.panic_code instanceof WebAssembly.Global, 'missing guest panic status');
assert.equal(instance.exports.panic_code.value,0,'initial guest panic status');
let actualGuest;
if(scenario==='underflow') {
  assert.throws(()=>instance.exports.main(),WebAssembly.RuntimeError,'underflow must trap');
  assert.equal(instance.exports.panic_code.value,1,'checked arithmetic overflow panic');
  actualGuest='overflow';
} else {
  const expected=scenario==='positive'?42n:-1n;
  assert.equal(instance.exports.main(),expected,'guest result mismatch');
  assert.equal(instance.exports.panic_code.value,0,'unexpected guest panic status');
  actualGuest=Number(expected);
}
console.log(JSON.stringify({variant,scenario,obligations:2,actualGuest,checkElision:false}));
