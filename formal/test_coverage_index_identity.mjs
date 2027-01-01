// Real compiler identity and disabled-artifact checks for the scalar Wasm profile.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {execFileSync,spawnSync} from "node:child_process";
import {mkdtempSync, readFileSync, rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
const compiler=resolve(process.argv[2]||"target/debug/attoc");
const sha=x=>createHash("sha256").update(x).digest("hex");
const digest=x=>sha(JSON.stringify(x));
const root=mkdtempSync(join(tmpdir(),"atto-identity-"));
function compile(args){execFileSync(compiler,args,{timeout:30000,stdio:"inherit"});}
const read=p=>readFileSync(p);
function guest(bytes, getters=false){
  const module=new WebAssembly.Module(bytes);
  assert.equal(WebAssembly.Module.imports(module).length,0,"fixture requires host imports");
  const x=new WebAssembly.Instance(module).exports;
  assert.ok(!WebAssembly.Module.exports(module).some(e=>e.kind==="memory"),"scalar fixture must not export memory");
  const exports=WebAssembly.Module.exports(module).filter(e=>e.name.startsWith("__atto_cov_"));
  const metadata=WebAssembly.Module.customSections(module,"atto.coverage.sites.v1");
  assert.equal(metadata.length,getters?1:0);
  const prefix=getters?"__atto_cov_site_":"__atto_cov_";
  const names=Array.from({length:exports.length},(_,i)=>prefix+i);
  assert.deepEqual(exports.map(e=>e.name).sort(),[...names].sort());
  assert.ok(exports.every(e=>e.kind===(getters?"function":"global")));
  // Import-only module with a () -> i64 function type, to check getter types.
  const signature=new WebAssembly.Module(Uint8Array.from([0,97,115,109,1,0,0,0,1,5,1,96,0,1,126,2,7,1,1,109,1,102,0,0]));
  if(getters) {
    for(const n of names) new WebAssembly.Instance(signature,{m:{f:x[n]}});
    let v=names.length, encoded=[];
    do { const b=v&127;v>>>=7;encoded.push(b|(v?128:0)); }while(v);
    assert.deepEqual([...new Uint8Array(metadata[0])],encoded);
  }
  const snapshot=()=>names.map(n=>{const g=x[n];const v=getters?g():g.value;assert.equal(typeof v,"bigint");return Number(v);});
  assert.ok(snapshot().every(v=>v===0));
  const ret=String(x.main()), counters=snapshot();
  assert.deepEqual(snapshot(),counters,"observation changed counters");
  assert.equal(String(x.main()),ret,"repeat execution changed result");
  assert.deepEqual(snapshot(),counters.map(v=>v*2),"repeat execution did not accumulate counters");
  const fresh=new WebAssembly.Instance(module).exports;
  assert.ok(names.every(n=>Number(getters?fresh[n]():fresh[n].value)===0),"fresh instance inherited counts");
  return {ret,counters};
}
try{
  // Identical source bytes and expected site traversal are also tested by Java.
  const nestedPath=resolve("formal/fixtures/index-nested.atto"), nestedFacts=join(root,"nested.jsonl");
  assert.equal(sha(read(nestedPath)),"f9d145a590d15f56d4eb2fa150c3958b097a414b0453c99388b4671db4204d62");
  compile(["--check",nestedPath,"--index",nestedFacts,"--index-unit","src/nested.atto"]);
  const nestedRows=read(nestedFacts).toString().trim().split("\n").map(JSON.parse);
  assert.equal(nestedRows[0].outcome,"accepted");
  assert.equal(nestedRows[0].source_sha256,"f9d145a590d15f56d4eb2fa150c3958b097a414b0453c99388b4671db4204d62");
  assert.deepEqual(nestedRows.filter(r=>r.kind==="site").map(r=>[r.id,r.guard]),[["clamp/3/site/0",null],["clamp/3/site/1","clamp/3/g0"],["clamp/3/site/2","clamp/3/g1"],["clamp/3/site/3","clamp/3/g2"],["clamp/3/site/4","clamp/3/g1"],["clamp/3/site/5","clamp/3/g3"],["clamp/3/site/6","clamp/3/g3"],["main/0/site/0",null],["main/0/site/1",null]]);
  console.log("PASS shared nested statement ordinal and guard inventory (9)");
  for(const [path,expected] of [["tests/fixtures/pass/04-binding-forms.atto","52"],["tests/fixtures/pass/14-for-c-style.atto","10"],["formal/fixtures/index-nested.atto","10"]]){
    const unit="src/fixture.atto", plain=join(root,"plain.wasm"), indexed=join(root,"index.wasm"), covered=join(root,"covered.wasm"), covOnly=join(root,"cover-only.wasm"), facts=join(root,"facts.jsonl"), map=join(root,"map.json"), mapOnly=join(root,"map-only.json");
    compile([path,"-o",plain]);
    compile([path,"--index",facts,"--index-unit",unit,"-o",indexed]);
    assert.deepEqual(read(plain),read(indexed),"indexing changed disabled artifact");
    compile([path,"--coverage=full","--coverage-map",map,"--index",facts,"--index-unit",unit,"-o",covered]);
    compile([path,"--coverage=full","--coverage-map",mapOnly,"--index-unit",unit,"-o",covOnly]);
    const getterWasm=join(root,"getter.wasm"), getterMap=join(root,"getter.json");
    const denied=spawnSync(compiler,[path,"--coverage-site-getters","-o",join(root,"denied.wasm")],{timeout:30000});
    assert.equal(denied.status,2,"getter flag without coverage must reject");
    compile([path,"--coverage=full","--coverage-site-getters","--coverage-map",getterMap,"--index-unit",unit,"-o",getterWasm]);
    const readOnly=JSON.parse(read(getterMap));
    const rows=read(facts).toString().trim().split("\n").map(JSON.parse);
    const h=rows.shift(), m=JSON.parse(read(map)), only=JSON.parse(read(mapOnly));
    assert.equal(h.outcome,"accepted");assert.equal(h.unit,unit);assert.equal(h.source_sha256,sha(read(path)));
    assert.equal(m.build.artifact_sha256,sha(read(covered)));
    assert.equal(m.build.compiler_sha256,sha(read(compiler)));
    const fingerprint=digest([h.source_sha256,h.compiler,h.compiler_version,h.compiler_git_sha,h.schema,h.outcome]);
    assert.equal(m.build.static_manifest_sha256,digest({config:"atto-index-facts-v1",units:[[unit,fingerprint]]}));
    assert.deepEqual(m.sites,only.sites,"index flag changed coverage identity");
    assert.deepEqual(readOnly.sites,m.sites,"getter profile changed coverage identity");
    assert.equal(readOnly.build.artifact_sha256,sha(read(getterWasm)));
    assert.notEqual(readOnly.build.config_sha256,m.build.config_sha256,"getter ABI must use distinct configuration");
    assert.deepEqual(read(covered),read(covOnly),"index flag changed instrumented artifact");
    const keys=new Map(rows.filter(r=>["function","site","guard"].includes(r.kind)).map(r=>[unit+"::"+r.id,r]));
    const ids=m.sites.map(s=>s.semantic_id);
    assert.equal(ids.length,new Set(ids).size);assert.deepEqual(ids,[...ids].sort());
    let common=0, extra=0;
    for(const site of m.sites){
      const row=keys.get(site.semantic_id);
      if(site.kind==="function"||site.kind==="region"){
        assert.ok(row,site.semantic_id+" missing compiler static key");
        assert.equal(row.kind,site.kind==="function"?"function":"site");
        assert.equal(site.file,unit);
        assert.equal(site.line,row.line);assert.equal(site.column,row.col);
        common++;
      }else if(row){assert.equal(row.kind,site.kind==="branch"?"guard":"site");common++;}
      else {assert.ok(site.semantic_id.includes("/coverage/"));extra++;}
    }
    assert.ok(common>0);
    // Preserve main's independent read-only function-entry pilot.
    const fnWasm=join(root,"functions.wasm");
    compile([path,"--coverage=functions","-o",fnWasm]);
    const fnModule=new WebAssembly.Module(read(fnWasm));
    assert.equal(WebAssembly.Module.customSections(fnModule,"atto.coverage.functions.v1").length,1);
    assert.equal(WebAssembly.Module.customSections(fnModule,"atto.coverage.sites.v1").length,0);
    const fnExports=new WebAssembly.Instance(fnModule).exports;
    const fnNames=Object.keys(fnExports).filter(k=>k.startsWith("__atto_cov_"));
    assert.ok(fnNames.length>0);
    for(let i=0;i<fnNames.length;i++){
      const getter=fnExports["__atto_cov_fn_"+i];
      assert.equal(typeof getter,"function");
      assert.equal(getter(),0);
    }
    assert.equal(String(fnExports.main()),expected);
    assert.ok(fnNames.some(n=>fnExports[n]()!==0));
    for(const flags of [
      ["--coverage=functions","--coverage=full","--coverage-map",getterMap],
      ["--coverage=full","--coverage=functions","--coverage-map",getterMap],
      ["--coverage=functions","--coverage-site-getters"],
      ["--coverage=functions","--coverage-map",getterMap],
    ]){
      const denied=spawnSync(compiler,[path,...flags,"-o",join(root,"mixed.wasm")],{timeout:30000});
      assert.equal(denied.status,2,"mixed coverage profiles must reject");
    }
    const a=guest(read(plain)), b=guest(read(covered)), c=guest(read(getterWasm),true);
    assert.deepEqual(c,b,"getter profile changed return value or counter census");
    assert.equal(a.ret,expected);assert.equal(b.ret,a.ret);assert.equal(a.counters.length,0);
    assert.equal(b.counters.length,ids.length);
    assert.ok(b.counters.some(x=>x>0));
    if(path==="formal/fixtures/index-nested.atto"){
      const branchHits=m.sites.flatMap((site,i)=>site.kind==="branch"?[b.counters[i]]:[]);
      assert.ok(branchHits.length>=3,"nested branch inventory absent");
      assert.ok(branchHits.includes(0),"untaken branches must remain unhit");
      assert.ok(branchHits.includes(1),"taken branches must be hit");
      const fnHits=m.sites.flatMap((site,i)=>site.kind==="function"?[b.counters[i]]:[]);
      assert.deepEqual(fnHits,[1,1],"main and clamp each entered once");
    }
    assert.ok(b.counters.every(x=>Number.isInteger(x)&&x>=0&&x<4294967295));
    console.log("PASS real compiler identity",path,JSON.stringify({common,extra,ret:b.ret,counters:b.counters.length}));
  }
}finally{rmSync(root,{recursive:true,force:true});}
