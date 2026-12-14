// Real compiler -> Wasm -> engine execution; no source-text evaluator.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
const dir=mkdtempSync(join(tmpdir(),'atto-pipe-guest-'));
const attoc=resolve(process.env.ATTOC||'target/debug/attoc');
const cases=[
 ['simple','@|hello|','"hello"'],
 ['tag','@@EOF|α😀 | caféEOF|','"α😀 | café"'],
 ['escaped','@@EOF|A EOF\\| BEOF|','"A EOF| B"'],
 ['dollar','@|\\${not_code}|','"${not_code}"'],
 ['empty','@||','""'],
 ['multiline','@@Q|A\nB Q|','"A\\nB "'],
];
function run(id,source,ok){
 const input=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 writeFileSync(input,source);
 const r=spawnSync(attoc,[input,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(r.error);assert.equal(r.signal,null);
 if(!ok){assert.notEqual(r.status,0,id);assert.equal(existsSync(out),false,id);return;}
 assert.equal(r.status,0,id+': '+r.stderr);
 const bytes=readFileSync(out);assert.ok(WebAssembly.validate(bytes));
 const module=new WebAssembly.Module(bytes);
 assert.deepEqual(WebAssembly.Module.imports(module),[]);
 const api=new WebAssembly.Instance(module,{}).exports;
 assert.equal(api.main(),42n,id);
 assert.equal(api.panic_code.value,0,id);
}
try {
 for(const [id,lit,expected] of cases){
  run(id,'pub fnc main():int { val string s = '+lit+'; return s == '+expected+' ? 42 : 17; }',true);
 }
 run('different','pub fnc main():int { val string s = @|a|; return s == "b" ? 17 : 42; }',true);
 for(const [id,source] of [
  ['dynamic','pub fnc main():int { return @|${1}| == "1" ? 42 : 17; }'],
  ['provider','pub fnc main():int { val string s=sql<>@@SQL|SELECT 1SQL|; return 42; }'],
  ['malformed','pub fnc main():int { val string s=@@EOF|x eof|; return 42; }'],
  ['integer','pub fnc main():int { val int x=@|42|; return x; }'],
  ['oversize','pub fnc main():int { val string s=@|'+'é'.repeat(2049)+'|; return 42; }'],
  ['import','import module x from @|std/unsafe|; pub fnc main():int { return 42; }'],
  ['telemetry','pub fnc main():int { telemetry.span(@|name|) { return 42; } }']
 ])run(id,source,false);
 console.log('PIPE_STATIC_WASM_GUEST_PASS positives=7 negatives=7');
}finally{rmSync(dir,{recursive:true,force:true});}
