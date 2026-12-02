// REAL native attoc -> checked typed IR -> guest Wasm execution. No JS matcher.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {dirname,join,resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const here=dirname(fileURLToPath(import.meta.url));
const compiler=process.env.ATTOC ?? resolve(here,'../target/debug/attoc');
assert.ok(existsSync(compiler),'real native attoc required for guest execution');
const root=mkdtempSync(join(tmpdir(),'atto-list-match-real-guest-'));
const cases=[
  ['list-pattern-rest-60.atto',60n,[5n,10n,20n,30n,40n,50n]],
  ['list-pattern-guard-once-0.atto',0n,[5n,-1n,5n,10n,20n,30n]],
  ['list-pattern-infix-30.atto',30n,[5n,10n,20n,30n,40n,50n]],
  ['list-pattern-anchored-no-match-7.atto',7n,[3n,10n,20n,30n]],
  ['list-pattern-full-width-1.atto',1n,[3n,10n,20n,30n]],
  ['list-pattern-leftmost-3.atto',3n,[3n,1n,2n,3n]],
  ['list-pattern-max-length-32.atto',32n,[32n,1n,2n,3n,4n,5n,6n,7n,8n,9n,10n,11n,12n,13n,14n,15n,16n,17n,18n,19n,20n,21n,22n,23n,24n,25n,26n,27n,28n,29n,30n,31n,32n]],
  ['list-pattern-standalone-rest-11.atto',11n,[32n,1n,2n,3n,4n,5n,6n,7n,8n,9n,10n,11n,12n,13n,14n,15n,16n,17n,18n,19n,20n,21n,22n,23n,24n,25n,26n,27n,28n,29n,30n,31n,32n]],
  // Empty List allocations carry only a zero length header, which cannot
  // uniquely identify an object by scanning otherwise zeroed linear memory.
  ['list-pattern-empty-list-9.atto',9n,[0n]],
  ['list-pattern-empty-rest-13.atto',13n,[0n]],
];
const sha=buf=>createHash('sha256').update(buf).digest('hex');
const compile=(input,output)=>spawnSync(compiler,[input,'-o',output],{
  encoding:'utf8',timeout:30000,maxBuffer:1<<20,
});
try {
  for(const [file,expected,words] of cases){
    const path=join(here,'fixtures/pass',file);
    const output=join(root,file+'.wasm');
    const result=compile(path,output);
    assert.equal(result.error,undefined,file+': compiler process failed');
    assert.equal(result.status,0,file+': compile failed: '+result.stderr);
    assert.ok(existsSync(output),file+': no guest artifact');
    const bytes=readFileSync(output);
    assert.ok(WebAssembly.validate(bytes),file+': invalid generated Wasm');
    const module=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],file+': no host list matcher is allowed');
    const instance=new WebAssembly.Instance(module,{});
    assert.equal(typeof instance.exports.main,'function',file+': no guest main');
    assert.equal(instance.exports.main(),expected,file+': wrong guest return');
    assert.equal(instance.exports.panic_code.value,0,file+': unexpected guest panic');
    assert.ok(instance.exports.memory instanceof WebAssembly.Memory,file+': no heap-backed list');
    const view=new DataView(instance.exports.memory.buffer);
    let found=0;
    for(let i=0;i+words.length*8<=view.byteLength;i+=8){
      if(words.every((value,j)=>view.getBigInt64(i+j*8,true)===value))found++;
    }
    if(words.length===1 && words[0]===0n){
      // There is no unique byte-pattern witness for a zero-element List.
      // This proves the guest has memory but not an unambiguous heap object.
      assert.ok(found>0,file+': empty heap must have a zero length word');
    }else{
      assert.equal(found,1,file+': guest heap must contain one contiguous List header and elements');
    }
    console.log(JSON.stringify({
      kind:'SOURCE_COMPILED_WASM_GUEST',
      source:file,source_sha256:sha(readFileSync(path)),guest_sha256:sha(bytes),
      expected_exit:String(expected),actual_exit:String(expected),imports:0,
      guest_heap_words:words.map(String),
      heap_witness:words.length===1 && words[0]===0n ? 'nonunique_empty' : 'unique_payload',panic_code:0
    }));
  }
  // Exhaust the supported anchor layouts through the actual CLI and Wasm
  // emitter. Distinct signed values reveal incorrectly selected cells.
  // The oracle enumerates prefix/suffix lengths, not compiler start offsets.
  let matrixCases=0;
  let matrixMatched=0;
  let matrixFallback=0;
  for(let n=0;n<=32;n++){
    const values=Array.from({length:n},(_,i)=>BigInt(i*7-113));
    for(let m=0;m<=16;m++){
      for(const leading of [false,true]){
        for(const trailing of [false,true]){
          if(m===0 && leading!==trailing)continue;
          const atoms=[];
          if(leading)atoms.push('...');
          if(m>0){
            for(let j=0;j<m-1;j++)atoms.push('is int');
            atoms.push('is int as val selected');
          }
          if(trailing && m>0)atoms.push('...');
          let expected=999n;
          let witness=false;
          // Search decompositions in shortest-prefix order. A standalone
          // rest consumes the entire List; an exact empty pattern only
          // matches an empty subject.
          if(m===0 && leading && trailing){
            witness=true;
            expected=321n;
          }else{
            outer: for(let prefix=0;prefix<=values.length;prefix++){
              for(let suffix=0;suffix<=values.length;suffix++){
                if((!leading && prefix!==0)||(!trailing && suffix!==0))continue;
                if(prefix+suffix+m!==values.length)continue;
                const fixed=values.slice(prefix,values.length-suffix);
                assert.equal(fixed.length,m);
                expected=m===0?321n:fixed.at(-1);
                witness=true;
                break outer;
              }
            }
          }
          const label='anchor-'+n+'-'+m+'-'+Number(leading)+'-'+Number(trailing);
          const source='pub fnc main(): int { val items: List<int> = List.of('+values.join(', ')+'); return match<int> items over on List.of('+atoms.join(', ')+') -> '+(m===0?'321':'selected')+', on _ -> 999 end; }';
          const input=join(root,label+'.atto');
          const output=join(root,label+'.wasm');
          writeFileSync(input,source);
          const result=compile(input,output);
          assert.equal(result.error,undefined,label+': compiler process error');
          assert.equal(result.status,0,label+': compile failed: '+result.stderr);
          assert.ok(existsSync(output),label+': no guest artifact');
          const bytes=readFileSync(output);
          assert.ok(WebAssembly.validate(bytes),label+': invalid Wasm');
          const mod=new WebAssembly.Module(bytes);
          assert.deepEqual(WebAssembly.Module.imports(mod),[],label+': unexpected imports');
          const guest=new WebAssembly.Instance(mod,{});
          assert.equal(guest.exports.main(),expected,label+': incorrect guest witness');
          assert.equal(guest.exports.panic_code.value,0,label+': unexpected panic');
          assert.ok(guest.exports.memory instanceof WebAssembly.Memory,label+': missing guest memory');
          matrixCases++;
          if(witness)matrixMatched++;else matrixFallback++;
          rmSync(input);
          rmSync(output);
        }
      }
    }
  }
  assert.equal(matrixCases,2178);
  assert.ok(matrixMatched>0 && matrixFallback>0);
  console.log('LIST_PATTERN_ANCHOR_MATRIX=PASS cases='+matrixCases+
    ' matched='+matrixMatched+' fallback='+matrixFallback);
  // Bounded literal/guard refinement: all short ternary-valued lists.
  // Distinguish structural witness selection from guard-based re-search.
  function enumerateGuardCases(){
   const out=[];for(let n=0;n<=5;n++)for(let code=0;code<3**n;code++){
    let k=code;const values=Array.from({length:n},()=>{const v=k%3-1;k=Math.floor(k/3);return v});
    const candidates=values.slice(0,-1).map((v,i)=>({literal:v,value:values[i+1]})).filter(x=>x.literal===0);
    const first=candidates[0],expected=first&&first.value>0?first.value:999;
    const retry=candidates.find(c=>c.value>0)?.value??999;
    out.push({values,expected,retry});
   }
   return out;
  }
  let guardCases=0,guardAccepted=0,guardRetryControls=0;
  for(const {values,expected,retry} of enumerateGuardCases()){
    const label='literal-guard-'+guardCases;
    const source='pub fnc main(): int { val items: List<int> = List.of('+values.join(', ')+'); return match<int> items over on List.of(..., 0, is int as val selected, ...) when selected > 0 -> selected, on _ -> 999 end; }';
    const input=join(root,label+'.atto'),output=join(root,label+'.wasm');
    writeFileSync(input,source);
    const result=compile(input,output);
    assert.equal(result.error,undefined,label+': compiler process error');
    assert.equal(result.status,0,label+': compile failed: '+result.stderr);
    assert.ok(existsSync(output),label+': no guest artifact');
    const bytes=readFileSync(output);
    assert.ok(WebAssembly.validate(bytes),label+': invalid Wasm');
    const mod=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(mod),[],label+': unexpected imports');
    const guest=new WebAssembly.Instance(mod,{});
    assert.equal(guest.exports.main(),BigInt(expected),label+': first structural witness/guard mismatch');
    assert.equal(guest.exports.panic_code.value,0,label+': unexpected panic');
    guardCases++;if(expected!==999)guardAccepted++;if(expected!==retry)guardRetryControls++;
    rmSync(input);rmSync(output);
  }
  assert.equal(guardCases,364);
  assert.equal(guardAccepted,90);
  assert.equal(guardRetryControls,42);
  console.log('LIST_PATTERN_GUARD_REFINEMENT=PASS cases='+guardCases+' accepted='+guardAccepted+' retry_counterexamples='+guardRetryControls);
  // Counted segments are checked source and guest memory predicates.
  const repeatCases=[
    [[7,7,8],'...(2 of 7, 1 of int)',42n],
    [[7,8,7],'...(2 of 7, 1 of int)',9n],
    [[0,7,7,8],'..., ...(2 of 7), ...',42n],
    [[0,7,8,7],'..., ...(2 of 7), ...',9n],
    [[7,7,8,0],'...(2 of 7, 1 of int)',9n],
    [[7,7,8],'...(0 of int), ...(3 of _)',42n],
    [[], '...(0 of int)',42n],
    [[1],'...(0 of int)',9n],
    [[1,2,3],'...(3 of is int)',42n],
    [Array(16).fill(1),'...(16 of int)',42n],
    [Array(17).fill(1),'...(16 of int)',9n],
  ];
  for(const [i,[values,pattern,expected]] of repeatCases.entries()){
    const input=join(root,'counted-'+i+'.atto'),output=join(root,'counted-'+i+'.wasm');
    writeFileSync(input,'pub fnc main(): int { val items: List<int> = List.of('+values.join(', ')+'); return match<int> items over on List.of('+pattern+') -> 42, on _ -> 9 end; }');
    const result=compile(input,output);
    assert.equal(result.error,undefined,'counted compiler process');
    assert.equal(result.status,0,result.stderr);
    const bytes=readFileSync(output);
    const module=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const guest=new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,pattern);
    assert.equal(guest.exports.panic_code.value,0);
    assert.ok(guest.exports.memory instanceof WebAssembly.Memory);
  }
  console.log('LIST_PATTERN_COUNTED_GUEST=PASS cases='+repeatCases.length);
  // Independent ordered brute-force oracle for multi-rest patterns.
  // Return the first complete structural witness, then evaluate the guard
  // once; no DP recurrence is shared with the compiler.
  const patterns=[
    ['...',0,'...','capture','...'],
    ['capture','...',0,'...'],
    ['...',0,'...','capture'],
  ];
  function firstWitness(pattern,values,i=0,j=0,capture=null){
    if(i===pattern.length)return j===values.length?{capture}:null;
    const atom=pattern[i];
    if(atom==='...'){
      for(let k=j;k<=values.length;k++){
        const r=firstWitness(pattern,values,i+1,k,capture);
        if(r!==null)return r;
      }
      return null;
    }
    if(j===values.length)return null;
    if(atom==='capture')return firstWitness(pattern,values,i+1,j+1,values[j]);
    return values[j]===atom?firstWitness(pattern,values,i+1,j+1,capture):null;
  }
  let dpCases=0,dpMatches=0,dpGuardRejections=0;
  for(let n=0;n<=5;n++)for(let k=0;k<3**n;k++){
    let v=k;
    const values=Array.from({length:n},()=>{const x=v%3-1;v=Math.floor(v/3);return x});
    for(const pattern of patterns){
      const witness=firstWitness(pattern,values);
      const expected=witness!==null&&witness.capture>0?BigInt(witness.capture):999n;
      if(witness!==null){dpMatches++;if(expected===999n)dpGuardRejections++;}
      const text=pattern.map(a=>a==='capture'?'is int as val selected':a).join(', ');
      const input=join(root,'interior-'+dpCases+'.atto'),output=join(root,'interior-'+dpCases+'.wasm');
      writeFileSync(input,'pub fnc main(): int { val items: List<int> = List.of('+values.join(', ')+'); return match<int> items over on List.of('+text+') when selected > 0 -> selected, on _ -> 999 end; }');
      const result=compile(input,output);
      assert.equal(result.error,undefined,'interior compiler process');
      assert.equal(result.status,0,result.stderr);
      const bytes=readFileSync(output);
      const module=new WebAssembly.Module(bytes);
      assert.deepEqual(WebAssembly.Module.imports(module),[]);
      const guest=new WebAssembly.Instance(module,{});
      assert.equal(guest.exports.main(),expected,text+' / '+values);
      assert.equal(guest.exports.panic_code.value,0);
      assert.ok(guest.exports.memory instanceof WebAssembly.Memory);
      dpCases++;rmSync(input);rmSync(output);
    }
  }
  assert.equal(dpCases,1092);
  assert.ok(dpMatches>0&&dpGuardRejections>0);
  console.log('LIST_PATTERN_INTERIOR_DP_GUEST=PASS cases='+dpCases+' matched='+dpMatches+' guard_rejections='+dpGuardRejections);
  // Restricted nonescaping immutable integer Tuple subject: exact width,
  // no unbounded rest. The internal scratch representation never escapes.
  const tupleCases=[
    ['int,int,int','7,7,8','...(2 of 7), is int','42',42n],
    ['int,int,int','7,8,7','...(2 of 7), is int','42',9n],
    ['int,int','1,2','is int','42',9n],
    ['int,int','1,2','is int, is int, is int','42',9n],
    ['int,int','1,2','is int as val x, is int as val y','x + y',3n],
    ['int','42,','is int as val x','x',42n],
    ['','','...(0 of int)','42',42n],
    ['int','1,','...(0 of int)','42',9n],
    ['int,int','1,2','...(2 of int)','42',42n],
  ];
  for(const [i,[ty,values,pattern,expr,expected]] of tupleCases.entries()){
    const input=join(root,'tuple-'+i+'.atto'),output=join(root,'tuple-'+i+'.wasm');
    writeFileSync(input,'pub fnc main(): int { val items: Tuple<'+ty+'> = ('+values+'); return match<int> items over on Tuple.of('+pattern+') -> '+expr+', on _ -> 9 end; }');
    const result=compile(input,output);
    assert.equal(result.error,undefined);
    assert.equal(result.status,0,result.stderr);
    const module=new WebAssembly.Module(readFileSync(output));
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const guest=new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,pattern);
    assert.equal(guest.exports.panic_code.value,0);
  }
  console.log('TUPLE_FIXED_INT_PATTERN_GUEST=PASS cases='+tupleCases.length);
  const typedTupleCases=[
    ['int,bool','42,true','is int as val x, is bool as val flag','flag eq true','x',42n],
    ['int,bool','42,false','is int as val x, is bool as val flag','flag eq true','x',9n],
    ['bool,int','true,42','true, is int as val x','','x',42n],
    ['bool,int','false,42','true, is int as val x','','x',9n],
    ['bool,int','true,42','1, is int as val x','','x',9n],
    ['int,int','1,42','true, is int as val x','','x',9n],
    ['bool,int','true,42','is int, is int as val x','','x',9n],
    ['bool,bool,int','true,false,42','...(2 of bool), is int as val x','','x',42n],
    ['bool,int','true,42','...(2 of int)','','42',9n],
    ['bool,int','false,42','...(0 of bool), false, is int as val x','','x',42n],
    ['bool,int','false,42','is bool as val flag, is int as val x','flag neq true','x',42n],
  ];
  for(const [i,[ty,values,pat,guard,expr,expected]] of typedTupleCases.entries()){
    const input=join(root,'typed-tuple-'+i+'.atto'),output=join(root,'typed-tuple-'+i+'.wasm');
    writeFileSync(input,'pub fnc main(): int { val items: Tuple<'+ty+'> = ('+values+'); return match<int> items over on Tuple.of('+pat+') '+(guard?'when '+guard+' ':'')+'-> '+expr+', on _ -> 9 end; }');
    const result=compile(input,output);
    assert.equal(result.error,undefined);
    assert.equal(result.status,0,result.stderr);
    const module=new WebAssembly.Module(readFileSync(output));
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const guest=new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,pat);
    assert.equal(guest.exports.panic_code.value,0);
    assert.equal(guest.exports.memory,undefined,'typed tuple must not expose collection linear memory');
    assert.ok(!WebAssembly.Module.exports(module).some(x=>x.kind==='memory'));
  }
  console.log('TUPLE_TYPED_SCALAR_PATTERN_GUEST=PASS cases='+typedTupleCases.length+' memory_exports=0');
  // Runtime checked overflow must trap from real generated guest Wasm.
  const overflowSource=join(here,'fixtures/pass/list-pattern-overflow-panic.atto');
  const overflowOutput=join(root,'overflow-panic.wasm');
  const overflowCompiler=compile(overflowSource,overflowOutput);
  assert.equal(overflowCompiler.error,undefined,'overflow fixture compiler error');
  assert.equal(overflowCompiler.status,0,'overflow source must compile: '+overflowCompiler.stderr);
  assert.ok(existsSync(overflowOutput));
  const overflowWasm=readFileSync(overflowOutput);
  assert.ok(WebAssembly.validate(overflowWasm),'overflow Wasm is invalid');
  const overflowModule=new WebAssembly.Module(overflowWasm);
  assert.deepEqual(WebAssembly.Module.imports(overflowModule),[],'overflow cannot use host extractor');
  const overflowGuest=new WebAssembly.Instance(overflowModule,{});
  assert.throws(()=>overflowGuest.exports.main(),WebAssembly.RuntimeError,
    'checked addition must trap rather than wrap or return');
  assert.equal(overflowGuest.exports.panic_code.value,1,'expected checked i64 overflow panic code');
  const base=readFileSync(join(here,'fixtures/pass/list-pattern-rest-60.atto'),'utf8');
  const negatives=[
    ['duplicate-binding',base.replace('is int as val b','is int as val a'),'E_PATTERN_BINDING'],
    ['unbound-result',base.replace('a + b + c','a + missing + c'),'E_PATTERN_BINDING'],
    ['mismatched-element-type',base.replace('is int as val b','is bool as val b'),'E_UNSUPPORTED'],
    ['malformed-list',base.replace('10, 20, 30, 40, 50','10, 20,'),'E_PATTERN_SOURCE'],
    ['unsupported-counted-type',base.replace('..., is int as val a','...(3 of bool), is int as val a'),'E_UNSUPPORTED'],
    ['zero-count-invalid-type',base.replace('..., is int as val a','...(0 of bool), is int as val a'),'E_UNSUPPORTED'],
    ['zero-count-binding',base.replace('..., is int as val a','...(0 of int as val x), is int as val a'),'E_PATTERN_BINDING'],
    ['counted-budget',base.replace('..., is int as val a','...(17 of int), is int as val a'),'E_PATTERN_BUDGET'],
    ['unlowered-fragment',base.replace('..., is int as val a','pattern.of<int>("..."), is int as val a'),'E_UNSUPPORTED'],
    ['unlowered-nested-rest',base.replace('..., is int as val a','..., ..., is int as val a'),'E_PATTERN_SOURCE'],
    ['reserved-subject',base.replace('val items: List<int>','val match: List<int>').replace('match<int> items over','match<int> match over'),'E_RESERVED'],
    ['reserved-capture',base.replace('is int as val a','is int as val return').replace('a + b + c','return + b + c'),'E_RESERVED'],
    ['nested-interior-rest',base.replace('is int as val b, is int as val c','is int as val b, ...(1 of ...), is int as val c'),'E_UNSUPPORTED'],
  ];
  for(const [name,source,diagnostic] of negatives){
    const input=join(root,name+'.atto');
    const output=join(root,name+'.wasm');
    writeFileSync(input,source);
    // An absent output is the only valid negative no-artifact proof.
    // attoc deliberately does not delete or rewrite pre-existing user files
    // when compilation fails, so never preseed this destination.
    assert.equal(existsSync(output),false,name+': test output must start absent');
    const result=compile(input,output);
    assert.equal(result.error,undefined,name+': compiler process failed');
    assert.notEqual(result.status,0,name+': malformed source was admitted');
    assert.ok(result.stderr.includes(diagnostic),name+': wrong diagnostic: '+result.stderr);
    assert.equal(existsSync(output),false,name+': failed compilation created an artifact');
  }
  // A separate regression checks the CLI's existing preservation contract:
  // compilation failures must not overwrite or delete a pre-existing file.
  // Such a stale file is NOT evidence that compilation succeeded.
  {
    const input=join(root,'preexisting-output-rejection.atto');
    const output=join(root,'preexisting-output-rejection.wasm');
    const sentinel=Buffer.from('PRESERVE_PREEXISTING_OUTPUT_ON_COMPILE_ERROR');
    writeFileSync(input,negatives[0][1]);
    writeFileSync(output,sentinel);
    const result=compile(input,output);
    assert.equal(result.error,undefined,'pre-existing output compiler process failed');
    assert.notEqual(result.status,0,'pre-existing output invalid input was admitted');
    assert.ok(result.stderr.includes(negatives[0][2]),'wrong pre-existing output diagnostic');
    assert.deepEqual(readFileSync(output),sentinel,
      'failed compilation must preserve an existing user file unchanged');
  }
  console.log('LIST_PATTERN_COMPILED_GUEST=PASS positives=10 overflow_panics=1 negatives='+negatives.length);
}finally {rmSync(root,{recursive:true,force:true});}
