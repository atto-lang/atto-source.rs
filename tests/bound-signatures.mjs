import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const dir=await mkdtemp(join(tmpdir(),'bound-signatures-'));
const base=`
define class Counter as
  pub mut int count = 0;
  constructor(int start) { self.count=start; }
  pub mtd add(int x):int { return self.count+x; }
  pub mtd pair(int x,int y):int { return self.count+x+y; }
  pub mtd read():int { return self.count; }
  mtd hidden():int { return self.count; }
end
fnc double_value(int x):int{return x*2;}
fnc choose(bool b,int x):int{if b {return x;}return 0;}
`;
const receiver='val c=new Counter(40);';
const bound=receiver+'const f=c.add::ref;';
let count=0;
async function check(body,want=42,extra=''){
  const file=join(dir,String(count++)),out=file+'.wasm';
  await writeFile(file+'.atto',base+extra+'pub fnc main():int{'+body+'}');
  const r=spawnSync(process.env.ATTOC,[file+'.atto','-o',out],{encoding:'utf8',timeout:20000});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  if(want===null){
    assert.notEqual(r.status,0,body);
    assert.doesNotMatch(r.stderr,/panicked/);
    await assert.rejects(access(out),{code:'ENOENT'});
    return;
  }
  assert.equal(r.status,0,body+r.stderr);
  const bytes=await readFile(out);
  const {instance,module}=await WebAssembly.instantiate(bytes,{});
  assert.deepEqual(WebAssembly.Module.imports(module),[]);
  if(want==='overflow'){
    assert.throws(()=>instance.exports.main(),WebAssembly.RuntimeError);
    assert.equal(instance.exports.panic_code.value,1);
    return bytes;
  }
  assert.equal(instance.exports.main(),BigInt(want),body);
  assert.equal(instance.exports.panic_code.value,0);
  return bytes;
}
try{
  assert.deepEqual(await check(bound+'return f::do 2;'),await check(receiver+'return c.add(2);'));
  await check(receiver+'const f=c.read::ref;return f::call!;',40);
  await check(receiver+'const f=c.pair::ref;const g=f::partial $,1;return g(1);');
  await check(receiver+'const f=c.pair::ref;const g=f::curry $, $;const h=g(1);return h(1);');
  await check(bound+'const g=f::compose double_value;return g(1);');
  await check('val a=new Counter(20);val b=new Counter(21);const f=a.add::ref;const g=b.add::ref;const h=f::and_then g;return h(1);');
  assert.deepEqual(await check("val c=new Counter(20);const f=c.add::ref;const h=f::and_then f;return h(2);"),await check("val c=new Counter(20);return c.add(c.add(2));"));
  await check("val x=new Writer();const w=x.bump::ref;return w(1);",null,"define class Writer as pub mut int n=0; pub mtd bump(int x):int { self.n=self.n+1;return self.n+x;} end ");
  await check(bound+'return f::arity!;',1);
  const trapClass='define class Bomb as pub mut int n=0; constructor(int x){self.n=x+1;} pub mtd read():int{return self.n;} end ';
  await check('val bomb=new Bomb(9223372036854775807);const f=bomb.read::ref;return f::arity!;', 'overflow',trapClass);
  await check('if describe()=="fnc()->int;effects=undeclared" {return 42;}return 0;', 'overflow',
    trapClass+'fnc describe():string{val bomb=new Bomb(9223372036854775807);const f=bomb.read::ref;return f::signature!;}');
  for(const bad of ['choose::signature','choose::signature !','choose::signature 1','choose::signature::ref','choose::signature()','unknown::signature!'])
    await check('return 42;',null,'fnc bad():string{return '+bad+';}');
  for(const [body,shape] of [
    ['const f=choose::curry!;const g=f(true);return g::signature!;','fnc(value int)->int'],
    [bound+'const g=f::compose double_value;return g::signature!;','fnc(value int)->int'],
    ['return choose::signature!;','fnc(value bool,value int)->int'],
    ['const f=choose::partial true,$;return f::signature::call!;','fnc(value int)->int'],
    ['const f=choose::curry!;return f::signature::do!;','fnc(value bool)->fnc(value int)->int'],
    [bound+'return f::signature!;','fnc(value int)->int'],
    [receiver+'const f=c.read::ref;return f::signature!;','fnc()->int']
  ])await check('if describe()=="'+shape+';effects=undeclared" {return 42;}return 0;',42,'fnc describe():string{'+body+'}');
  for(const bad of [
    'return f;', 'return f(true);','return f();','return f::arity::ref;',
    'return f::signature;', 'return f::signature 1;', 'return f::signature::ref;',
    'const c=new Counter(2);return f(2);','val other=take! c;return f(2);',
    'const g=c.hidden::ref;return g::arity!;', 'const g=c.missing::ref;return g::arity!;',
    'const g=f::partial true;return g::arity!;'
  ])await check(bound+bad,null);
  await check(bound.replace('val c','let c')+'return f(2);',null);
  console.log(count+' bound and metadata checks passed');
}finally{await rm(dir,{recursive:true,force:true});}
