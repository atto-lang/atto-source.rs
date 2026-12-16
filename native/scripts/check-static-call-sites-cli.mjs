import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
const compiler=resolve(process.argv[2]);
const dir=mkdtempSync(join(tmpdir(),'atto-call-sites-'));
try {
 const file=join(dir,'main.ores');
 const source='fnc id(int x):int{return x;} fnc add(int a,int b):int{return a+b;} pub fnc main():int{return add(id(20),id(22));}';
 const run=(args)=>spawnSync(compiler,args,{encoding:'utf8',timeout:10000});
 writeFileSync(file,source);
 const out=run(['--static-call-sites',file]);
 assert.equal(out.status,0,out.stderr);
 const r=JSON.parse(out.stdout);
 assert.equal(r.unit,'sha256:'+createHash('sha256').update(source).digest('hex'));
 assert.equal(r.site_count,3); assert.equal(r.distinct_edge_count,2);
 assert.equal(r.communication_complete,false);
 assert.deepEqual(r.sites.map(s=>s.callee),['__root__.add/2','__root__.id/1','__root__.id/1']);
 assert.equal(run(['--static-call-sites',file]).stdout,out.stdout);
 for (const args of [['--static-facts',file],['--release','--static-call-sites',file],['--strict-aot','--static-call-sites',file],['--hard-rt','--static-call-sites',file],['--freestanding','--static-call-sites',file],['--checked-i64','--static-call-sites',file],['--static-call-sites',file,'extra']]) {
   const bad=run(args); assert.equal(bad.status,1,bad.stderr); assert.equal(bad.stdout,'');
 }
 for(const badSource of [Buffer.from([0xff]),'\ufeff'+source,source+'\0','pub fnc main():int{return missing(42);}','pub fnc main():int{return id();} fnc id(int x):int{return x;}']) {
   writeFileSync(file,badSource);
   const bad=run(['--static-call-sites',file]);assert.equal(bad.status,1,bad.stderr);assert.equal(bad.stdout,'');
 }
 console.log('CHECKED_CALL_SITE_CLI_PASS');
} finally {rmSync(dir,{recursive:true,force:true});}
