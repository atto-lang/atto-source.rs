import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const src=readFileSync(new URL('../core/perf_policy.atto',import.meta.url),'utf8');
const executable=src.replace(/\/\/[^\n]*/g,'');
const body=(start,stop)=>executable.split('pub fnc '+start)[1]?.split('pub fnc '+stop)[0]??'';
test('pure source contains the five required independently owned core functions',()=>{
 assert.match(executable,/define module core as/);
 for(const name of ['perf_valid_probe','perf_should_sample','perf_duration_ns','perf_can_record','perf_next_dropped'])
  assert.match(executable,new RegExp('pub fnc '+name+'\\('));
});
test('core admission has no runtime clocks, imports, heap, I/O or eval',()=>{
 assert.doesNotMatch(executable,/process\.|stdio\.|import |malloc|new Array|\bnew\b|eval\(|spawn|await |thread/);
});
test('portable sampling has guarded literal-only division and bounded doubling/reduction',()=>{
 const sample=body('perf_should_sample','perf_duration_ns');
 assert.match(sample,/sample_key < 0 \|\| every_n < 1 \|\| every_n > 65536/);
 assert.ok(sample.indexOf('every_n < 1')<sample.indexOf('while step'));
 assert.match(sample,/while step <= Integer\.div_trunc\(sample_key, 2\) do\s+step = step \+ step;/);
 assert.match(sample,/while step >= every_n do/);
 assert.match(sample,/if remaining >= step; do\s+remaining = remaining - step;/);
 assert.match(sample,/step = Integer\.div_trunc\(step, 2\);/);
 assert.match(sample,/return remaining == 0;/);
 assert.deepEqual([...sample.matchAll(/Integer\.div_trunc\(\w+, (\w+)\)/g)].map(m=>m[1]),['2','2']);
 assert.doesNotMatch(sample,/\//);
 assert.doesNotMatch(sample,/%/);
});
test('finite owner capacity and disabled path are checked before occupation',()=>{
 const cap=body('perf_can_record','perf_next_dropped');
 assert.match(cap,/!enabled/);
 assert.match(cap,/capacity < 1 \|\| capacity > 65536/);
 assert.match(cap,/occupied >= 0 && occupied < capacity/);
});
test('saturating drop count and monotonic-only elapsed math',()=>{
 const elapsed=body('perf_duration_ns','perf_can_record');
 assert.match(elapsed,/started_ns <= 0 \|\| finished_ns < started_ns/);
 assert.match(elapsed,/finished_ns - started_ns/);
 const drop=executable.split('pub fnc perf_next_dropped')[1];
 assert.match(drop,/dropped >= 2147483647/);
 assert.match(drop,/return dropped \+ 1/);
});

test('guarded quotient and product satisfy signed i64 bounds for all divisor values and boundary numerators',()=>{
 const max=(1n<<63n)-1n,min=-(1n<<63n);
 let accepted=0,rejected=0;
 function check(x,d){
  if(x<0n||d<1n||d>65536n){rejected++;return;}
  accepted++;
  const q=x/d,p=q*d;
  assert.ok(q>=0n&&p>=0n&&p<=x&&p<=max);
  assert.equal(p===x,x%d===0n);
 }
 for(let d=1n;d<=65536n;d++)for(const x of [0n,1n,d-1n,d,d+1n,max-1n,max])check(x,d);
 for(const d of [min,-1n,0n,65537n,max])for(const x of [min,-1n,0n,1n,max])check(x,d);
 for(const d of [1n,2n,65536n])for(const x of [min,-1n])check(x,d);
 assert.equal(accepted,458752);assert.equal(rejected,31);
});

test('bounded portable sampling model matches mathematical remainder',()=>{
 const max=(1n<<63n)-1n,min=-(1n<<63n);
 let count=0,maxSteps=0;
 function portable(x,d){
  if(x<0n||d<1n||d>65536n)return false;
  if(d===1n||x===0n)return true;
  if(x<d)return false;
  let step=d,remaining=x,k=0;
  while(step<=x/2n){
   step+=step;k++;
   assert.ok(step<=max&&k<=62);
  }
  while(step>=d){
   if(remaining>=step)remaining-=step;
   step/=2n;k++;
   assert.ok(remaining>=0n&&k<=125);
  }
  maxSteps=Math.max(maxSteps,k);
  return remaining===0n;
 }
 function check(x,d){count++;assert.equal(portable(x,d),x>=0n&&d>=1n&&d<=65536n&&x%d===0n);}
 for(let d=1n;d<=65536n;d++)for(const x of [0n,1n,d-1n,d,d+1n,max-1n,max])check(x,d);
 for(const d of [min,-1n,0n,65537n,max])for(const x of [min,-1n,0n,1n,max])check(x,d);
 for(const d of [1n,2n,65536n])for(const x of [min,-1n])check(x,d);
 let x=123456789n;
 for(let i=0;i<20000;i++){x=(6364136223846793005n*x+1442695040888963407n)&max;check(x,1n+x%65536n);}
 assert.equal(count,478783);assert.equal(maxSteps,123);
});
