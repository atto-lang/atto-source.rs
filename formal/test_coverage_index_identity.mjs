// Real compiler identity and disabled-artifact checks for the scalar Wasm profile.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {execFileSync} from "node:child_process";
import {mkdtempSync, readFileSync, rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
const compiler=resolve(process.argv[2]||"target/debug/attoc");
const sha=x=>createHash("sha256").update(x).digest("hex");
const digest=x=>sha(JSON.stringify(x));
const root=mkdtempSync(join(tmpdir(),"atto-identity-"));
function compile(args){execFileSync(compiler,args,{timeout:30000,stdio:"inherit"});}
const read=p=>readFileSync(p);
function guest(bytes){
  const module=new WebAssembly.Module(bytes);
  assert.equal(WebAssembly.Module.imports(module).length,0,"fixture requires host imports");
  const x=new WebAssembly.Instance(module).exports;
  const ret=String(x.main());
  const counters=Object.keys(x).filter(k=>k.startsWith("__atto_cov_"));
  return {ret,counters:counters.map((_,i)=>{const g=x["__atto_cov_"+i];assert.ok(g instanceof WebAssembly.Global);return Number(g.value);})};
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
  for(const [path,expected] of [["tests/fixtures/pass/04-binding-forms.atto","52"],["tests/fixtures/pass/14-for-c-style.atto","10"]]){
    const unit="src/fixture.atto", plain=join(root,"plain.wasm"), indexed=join(root,"index.wasm"), covered=join(root,"covered.wasm"), covOnly=join(root,"cover-only.wasm"), facts=join(root,"facts.jsonl"), map=join(root,"map.json"), mapOnly=join(root,"map-only.json");
    compile([path,"-o",plain]);
    compile([path,"--index",facts,"--index-unit",unit,"-o",indexed]);
    assert.deepEqual(read(plain),read(indexed),"indexing changed disabled artifact");
    compile([path,"--coverage=full","--coverage-map",map,"--index",facts,"--index-unit",unit,"-o",covered]);
    compile([path,"--coverage=full","--coverage-map",mapOnly,"--index-unit",unit,"-o",covOnly]);
    const rows=read(facts).toString().trim().split("\n").map(JSON.parse);
    const h=rows.shift(), m=JSON.parse(read(map)), only=JSON.parse(read(mapOnly));
    assert.equal(h.outcome,"accepted");assert.equal(h.unit,unit);assert.equal(h.source_sha256,sha(read(path)));
    assert.equal(m.build.artifact_sha256,sha(read(covered)));
    assert.equal(m.build.compiler_sha256,sha(read(compiler)));
    const fingerprint=digest([h.source_sha256,h.compiler,h.compiler_version,h.compiler_git_sha,h.schema,h.outcome]);
    assert.equal(m.build.static_manifest_sha256,digest({config:"atto-index-facts-v1",units:[[unit,fingerprint]]}));
    assert.deepEqual(m.sites,only.sites,"index flag changed coverage identity");
    assert.deepEqual(read(covered),read(covOnly),"index flag changed instrumented artifact");
    const keys=new Map(rows.filter(r=>r.kind==="function"||r.kind==="site").map(r=>[unit+"::"+r.id,r]));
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
      }else if(row){assert.equal(row.kind,"site");common++;}
      else {assert.ok(site.semantic_id.includes("/coverage/"));extra++;}
    }
    assert.ok(common>0);
    const a=guest(read(plain)), b=guest(read(covered));
    assert.equal(a.ret,expected);assert.equal(b.ret,a.ret);assert.equal(a.counters.length,0);
    assert.equal(b.counters.length,ids.length);
    assert.ok(b.counters.some(x=>x>0));
    assert.ok(b.counters.every(x=>Number.isInteger(x)&&x>=0&&x<4294967295));
    console.log("PASS real compiler identity",path,JSON.stringify({common,extra,ret:b.ret,counters:b.counters.length}));
  }
}finally{rmSync(root,{recursive:true,force:true});}
