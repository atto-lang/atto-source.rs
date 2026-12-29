// REFERENCE_LOWERING_ONLY: closed typed IR -> C -> Wasm; not attoc output.
// Fixed two-context frames, three lexical sites, unsigned scalar operations.
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const TYPES = new Set(['u64','bool']);
const OPS = {add:'u64',xor:'u64',choose:'bool'};
function lower(sites) {
  if (!Array.isArray(sites)||sites.length<1||sites.length>3) throw Error('site quota');
  const ids=new Set();
  for(const s of sites){
    if(!Number.isInteger(s.id)||s.id<1||s.id>3||ids.has(s.id)) throw Error('site identity');
    ids.add(s.id);
    if(!TYPES.has(s.type)||!Object.hasOwn(OPS,s.op)||OPS[s.op]!==s.type) throw Error('capture type');
  }
  const handlers=sites.map(s=>`static void handler_${s.id}(Frame* f, ${s.type==='bool'?'u32':'u64'} v) { f->effect=${s.op==='add'?'f->effect+v':s.op==='xor'?'f->effect^v':'v?f->effect+17u:f->effect+3u'}; f->trace=f->trace*4u+${s.id}u; }`).join('\n');
  const validate=sites.map(s=>`case ${s.id}: ${s.type==='bool'?'if(value>1u)return 0;':''} break;`).join('\n');
  const dispatch=sites.map(s=>`case ${s.id}: handler_${s.id}(f,${s.type==='bool'?'(u32)':' '}r->value);break;`).join('\n');
  return `typedef unsigned u32; typedef unsigned long long u64;
_Static_assert(sizeof(u32)==4 && sizeof(u64)==8,"scalar widths");
enum {FREE,RUNNING,PARKED,DRAINING,TERMINAL};
typedef struct {u32 site,active;u64 value;} Record;
typedef struct {u32 gen,phase,count,cause;u64 result,effect,trace;Record records[3];} Frame;
static Frame frames[2];
static Frame* lookup(u32 h){u32 i=h&255u,g=h>>8;if(i<1||i>2||!g)return 0;Frame* f=&frames[i-1];return f->phase!=FREE&&f->gen==g?f:0;}
${handlers}
u32 dc_admit(u32 i){if(i>1)return 0;Frame* f=&frames[i];if(f->phase!=FREE||f->gen==0xffffffu)return 0;++f->gen;f->phase=RUNNING;return (f->gen<<8)|(i+1);}
u32 dc_register(u32 h,u32 site,u64 value){Frame* f=lookup(h);if(!f||f->phase!=RUNNING||f->count==3)return 0;switch(site){${validate}default:return 0;}for(u32 i=0;i<f->count;i++)if(f->records[i].site==site)return 0;Record* r=&f->records[f->count];r->site=site;r->value=value;r->active=1;++f->count;return 1;}
u32 dc_park(u32 h){Frame* f=lookup(h);if(!f||f->phase!=RUNNING)return 0;f->phase=PARKED;return 1;}
u32 dc_resume(u32 h){Frame* f=lookup(h);if(!f||f->phase!=PARKED)return 0;f->phase=RUNNING;return 1;}
u32 dc_begin(u32 h,u32 cause,u64 result){Frame* f=lookup(h);if(!f||cause<1||cause>3||(f->phase!=RUNNING&&!(f->phase==PARKED&&cause==2)))return 0;f->cause=cause;f->result=cause==1?result:0;f->phase=DRAINING;return 1;}
u32 dc_step(u32 h){Frame* f=lookup(h);if(!f||f->phase!=DRAINING)return 0;if(!f->count){f->phase=TERMINAL;return 2;}Record* r=&f->records[f->count-1];if(!r->active)return 0;r->active=0;switch(r->site){${dispatch}default:__builtin_trap();}r->site=0;r->value=0;--f->count;return 1;}
u64 dc_result(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->result:0;}
u64 dc_effect(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->effect:0;}
u64 dc_trace(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->trace:0;}
u32 dc_release(u32 h){Frame* f=lookup(h);if(!f||f->phase!=TERMINAL||f->count)return 0;f->cause=0;f->result=f->effect=f->trace=0;f->phase=FREE;return 1;}
u32 dc_storage(void){return (u32)(unsigned long)frames;}
u32 dc_storagebytes(void){return (u32)sizeof(frames);}
`;
}
const profiles=[
 [{id:1,type:'u64',op:'add'},{id:2,type:'bool',op:'choose'},{id:3,type:'u64',op:'xor'}],
 [{id:1,type:'bool',op:'choose'},{id:2,type:'u64',op:'xor'},{id:3,type:'u64',op:'add'}],
 [{id:1,type:'u64',op:'xor'},{id:2,type:'u64',op:'add'},{id:3,type:'bool',op:'choose'}],
];
for(const invalid of [[],[{id:0,type:'u64',op:'add'}],[{id:1,type:'bool',op:'add'}],[{id:1,type:'u64',op:'toString'}],[profiles[0][0],profiles[0][0]],Array(4).fill(profiles[0][0])]) assert.throws(()=>lower(invalid));
const seqs=[[]];for(const a of [1,2,3]){seqs.push([a]);for(const b of [1,2,3])if(a!==b){seqs.push([a,b]);for(const c of [1,2,3])if(c!==a&&c!==b)seqs.push([a,b,c]);}}
const exports=['admit','register','park','resume','begin','step','result','effect','trace','release','storage','storagebytes'];
const dir=mkdtempSync(join(tmpdir(),'atto-typed-cleanup-'));
let builds=0,cases=0,handlers=0,rejected=0;
try {
 for(const sites of profiles) for(const opt of ['0','2']){
  const src=join(dir,'profile.c'),wasm=join(dir,'profile.wasm');writeFileSync(src,lower(sites));
  const cc=spawnSync('clang',['--target=wasm32',`-O${opt}`,'-Wall','-Wextra','-Werror','-nostdlib','-Wl,--no-entry','-Wl,--initial-memory=131072','-Wl,--max-memory=131072',...exports.map(n=>`-Wl,--export=dc_${n}`),'-o',wasm,src],{encoding:'utf8'});
  assert.equal(cc.status,0,cc.stderr);const mod=new WebAssembly.Module(readFileSync(wasm));assert.deepEqual(WebAssembly.Module.imports(mod),[]);builds++;
  for(const seq of seqs)for(const cause of [1,2,3])for(const b of [0n,1n])for(const v of [0n,1n,0xffffffffffffffffn,0x8000000000000000n]){
   const x=new WebAssembly.Instance(mod,{}).exports;const a=x.dc_admit(0),peer=x.dc_admit(1);assert.ok(a&&peer&&a!==peer);
   const snap=()=>Buffer.from(new Uint8Array(x.memory.buffer,x.dc_storage(),x.dc_storagebytes()));
   const no=(fn,...args)=>{const before=snap();assert.equal(fn(...args),0);assert.deepEqual(snap(),before);rejected++;};
   const yes=(fn,...args)=>assert.equal(fn(...args),1);
   const bool=sites.find(s=>s.type==='bool').id;
   no(x.dc_register,a,bool,2n);no(x.dc_register,a,0,0n);no(x.dc_admit,0);
   const vals=new Map(seq.map(id=>[id,id===bool?b:v]));
   for(const id of seq){yes(x.dc_register,a,id,vals.get(id));no(x.dc_register,a,id,vals.get(id));}
   yes(x.dc_register,peer,bool,1n);yes(x.dc_park,a);no(x.dc_register,a,bool,b);no(x.dc_release,a);
   if(cause!==2)yes(x.dc_resume,a);
   yes(x.dc_begin,a,cause,42n);no(x.dc_begin,a,1,7n);no(x.dc_resume,a);
   let effect=0n,trace=0n;
   for(const id of [...seq].reverse()){
    const s=sites.find(s=>s.id===id),value=vals.get(id);effect=BigInt.asUintN(64,s.op==='add'?effect+value:s.op==='xor'?effect^value:effect+(value?17n:3n));trace=trace*4n+BigInt(id);
    yes(x.dc_step,a);handlers++;no(x.dc_release,a);
   }
   assert.equal(x.dc_step(a),2);no(x.dc_step,a);assert.equal(BigInt.asUintN(64,x.dc_effect(a)),effect);assert.equal(x.dc_trace(a),trace);assert.equal(x.dc_result(a),cause===1?42n:0n);
   yes(x.dc_release,a);const fresh=x.dc_admit(0);assert.notEqual(a,fresh);no(x.dc_register,a,bool,b);yes(x.dc_begin,fresh,1,9n);assert.equal(x.dc_step(fresh),2);assert.equal(x.dc_effect(fresh),0n);yes(x.dc_release,fresh);
   yes(x.dc_begin,peer,1,11n);yes(x.dc_step,peer);assert.equal(x.dc_step(peer),2);assert.equal(x.dc_effect(peer),17n);assert.equal(x.dc_trace(peer),BigInt(bool));yes(x.dc_release,peer);
   assert.equal(x.memory.buffer.byteLength,131072);cases++;
  }
 }
 console.log(JSON.stringify({builds,cases,handlers,rejected,invalid_ir:6}));
}finally{rmSync(dir,{recursive:true,force:true});}
