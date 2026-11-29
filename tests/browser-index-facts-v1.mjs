// Actual compiled browser compiler Wasm vs exact native attoc output.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const [wasm,native]=process.argv.slice(2);
assert.ok(wasm&&native,'usage: node tests/browser-index-facts-v1.mjs COMPILER.wasm ATTOC');
const {instance}=await WebAssembly.instantiate(readFileSync(wasm),{});
const e=instance.exports;
assert.equal(typeof e.compile_index_facts_v1,'function');
const cap=e.input_capacity(),ptr=e.input_ptr();
function input(source,unit=''){
  const a=Buffer.from(source),b=Buffer.from(unit);
  assert.ok(a.length+b.length<=cap);
  const mem=new Uint8Array(e.memory.buffer);
  mem.set(a,ptr);mem.set(b,ptr+a.length);
  return [a.length,b.length];
}
function result(){return Buffer.from(new Uint8Array(e.memory.buffer,e.result_ptr(),e.result_length()));}
const d=mkdtempSync(join(tmpdir(),'atto-browser-index-'));
try{
  const src=join(d,'case.atto'),facts=join(d,'facts.jsonl');
  const cases=[
    'fnc increment(int input): int { return input + 1; }\nfnc twice(int input): int { return input + input; }\nfnc main(): int { return twice(increment(10)); }\n',
    'fnc choose(int first, int second): int { return first - second; }\nfnc main(): int { return choose(42, 21); }\n',
    'fnc main(): int { return 2 + 3 * 4; }\n'];
  const graphCases=[
    ['subtract(y, x + y + x)', ['y','x','y','x'], [{reads:['y'],direct:true},{reads:['x','y'],direct:false}]],
    ['subtract(y + x + y, x)', ['y','x','y','x'], [{reads:['y','x'],direct:false},{reads:['x'],direct:true}]],
    ['subtract(42, y)', ['y'], [{reads:[],direct:false},{reads:['y'],direct:true}]]
  ].map(([expr,refs,args])=>({
    source:'fnc subtract(int a, int b): int { return a - b; }\nfnc relay(int x, int y): int { return '+expr+'; }\nfnc main(): int { return relay(3, 8); }\n',
    refs,args
  }));
  const graphBySource=new Map(graphCases.map(x=>[x.source,x]));
  cases.push(...graphCases.map(x=>x.source));
  for(const source of cases){
    const unit='src/日本😀/logical "key';
    writeFileSync(src,source);
    const run=spawnSync(resolve(native),['--check',src,'--index',facts,'--index-unit',unit],{encoding:'utf8',timeout:30000});
    assert.equal(run.status,0,run.stderr);
    const [len]=input(source);assert.equal(e.compile(len),0);
    const before=result();assert.equal(before.subarray(0,4).toString('hex'),'0061736d');
    assert.equal(e.compile_index_facts_v1(...input(source,unit)),0);
    const actual=result();
    assert.deepEqual(actual,readFileSync(facts),'exact native/Wasm-hosted sidecar equivalence');
    const rows=actual.toString('utf8').trimEnd().split('\n').map(JSON.parse);
    assert.equal(rows[0].unit,unit);assert.ok(rows.some(x=>x.kind==='function'));
    const graph=graphBySource.get(source);
    if(graph){
      const id='relay/2',callee='subtract/2',binding=x=>id+'#'+x+'@0';
      const args=graph.args.map(a=>({reads:a.reads.map(binding),direct:a.direct}));
      const body=rows.filter(r=>r.fn===id);
      const calls=body.filter(r=>r.kind==='call');
      assert.equal(calls.length,1);
      assert.deepEqual([calls[0].callee,calls[0].certainty,calls[0].args],[callee,'EXACT',args]);
      const refs=body.filter(r=>r.kind==='ref').map(r=>[r.binding,r.access]);
      assert.deepEqual(refs.sort(),graph.refs.map(x=>[binding(x),'read']).sort());
      const expected=args.flatMap((a,i)=>a.reads.map(src=>[callee+'#param'+i,src,a.direct?'PASSED_AS':'PASSED_DERIVED']));
      expected.push([id+'#return',callee+'#return','RETURNED_FROM']);
      assert.deepEqual(body.filter(r=>r.kind==='flow').map(r=>[r.dst,r.src,r.rel]).sort(),expected.sort());
    }
    assert.equal(e.compile(input(source)[0]),0);
    assert.deepEqual(result(),before,'indexing cannot alter subsequent ordinary guest artifact');
    // Stage each negative immediately before its own call; precomputing
    // input() arguments would overwrite the shared transport prematurely.
    const badCalls=[
      ()=>input(source,'../bad'),
      ()=>input(source,Buffer.from([255])),
      ()=>input('fnc main():int{return missing;}','unit'),
      ()=>input(Buffer.from([255]),'unit'),
      ()=>[-1,0],()=>[cap,1],()=>[0,-1]
    ];
    for(const stage of badCalls){
      assert.equal(e.compile_index_facts_v1(...input(source,unit)),0);
      assert.ok(e.result_length()>0);
      assert.equal(e.compile_index_facts_v1(...stage()),1);
      assert.equal(e.result_length(),0,'no stale accepted sidecar after failure');
    }
    // A failed index call must not contaminate the next successful call.
    assert.equal(e.compile_index_facts_v1(...input(source,unit)),0);
    assert.deepEqual(result(),actual);
  }
  console.log('BROWSER_INDEX_FACTS_V1_PASS cases=6 native_byte_equivalence=6 ordinary_guest_artifact_equivalence=6 negative_controls=42 independent_graph_cases=3');
}finally{rmSync(d,{recursive:true,force:true});}
