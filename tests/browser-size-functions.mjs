// Attribute actual Wasm code bodies by function index and optional name section.
// No source-language semantics or production compiler qualification implied.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';

export function attribute(bytes) {
  assert.ok(WebAssembly.validate(bytes),'invalid Wasm module');
  const mod = new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[],'requires import-free compiler');
  let i=8, bodies=[], names=new Map(), sectionBytes=0, nameCount=0;
  const standard=createHash('sha256').update(bytes.subarray(0,8));
  function leb(end) {
    let v=0;
    for(let k=0;k<5;k++){
      assert.ok(i<end,'truncated u32');
      const b=bytes[i++];v+=(b&127)*2**(7*k);
      if(!(b&128)){assert.ok(v<=0xffffffff,'u32 overflow');return v;}
    }
    throw Error('invalid u32');
  }
  function str(end){
    const n=leb(end);assert.ok(i+n<=end,'truncated name');
    const s=new TextDecoder('utf-8',{fatal:true}).decode(bytes.subarray(i,i+n));i+=n;return s;
  }
  while(i<bytes.length){
    const start=i,id=bytes[i++],size=leb(bytes.length),end=i+size;
    assert.ok(end<=bytes.length,'section bounds');
    if(id===10){
      const n=leb(end);
      for(let j=0;j<n;j++){
        const len=leb(end);assert.ok(i+len<=end,'body bounds');
        bodies.push({index:j,bytes:len,sha256:createHash('sha256').update(bytes.subarray(i,i+len)).digest('hex')});i+=len;
      }
      assert.equal(i,end);
    }else if(id===0 && str(end)==='name'){
      while(i<end){
        const sub=bytes[i++],n=leb(end),stop=i+n;assert.ok(stop<=end,'name subsection bounds');
        if(sub===1){
          const count=leb(stop);
          for(let j=0;j<count;j++){
            const idx=leb(stop),name=str(stop);assert.ok(!names.has(idx),'duplicate function name index');
            names.set(idx,name);nameCount++;
          }
          assert.equal(i,stop);
        }
        i=stop;
      }
    }
    if(id!==0)standard.update(bytes.subarray(start,end));
    i=end;sectionBytes+=end-start;
  }
  assert.equal(sectionBytes+8,bytes.length);
  for(const idx of names.keys())assert.ok(idx<bodies.length,'name index outside function inventory');
  const bodyBytes=bodies.reduce((a,b)=>a+b.bytes,0);
  const largest=bodies.map(b=>({...b,name:names.get(b.index)??null})).sort((a,b)=>b.bytes-a.bytes||a.index-b.index).slice(0,50);
  return {bytes:bytes.length,functions:bodies.length,namedFunctions:nameCount,bodyBytes,nonBodyBytes:bytes.length-bodyBytes,largest,standardSectionsSha256:standard.digest('hex'),bodyDigests:bodies.map(b=>b.sha256)};
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [raw,named]=process.argv.slice(2);
  assert.ok(raw&&named,'usage: node tests/browser-size-functions.mjs STRIPPED.wasm NAMED.wasm');
  const a=attribute(readFileSync(raw)),b=attribute(readFileSync(named));
  const exact=JSON.stringify(a.bodyDigests)===JSON.stringify(b.bodyDigests);
  const exactStandardSections=a.standardSectionsSha256===b.standardSectionsSha256;
  assert.ok(b.namedFunctions>0,'named build has no function labels');
  delete a.bodyDigests;delete b.bodyDigests;
  console.log(JSON.stringify({kind:'function-size-attribution',raw:a,named:b,exactBodyIdentity:exact,exactStandardSections}));
  // A named diagnostic build may differ; never attribute its names to raw code
  // unless the entire standard-section byte sequence also matches.
  if(!exact||!exactStandardSections)console.log('NAMED_BUILD_ONLY: function labels are not certified for stripped binary');
}
