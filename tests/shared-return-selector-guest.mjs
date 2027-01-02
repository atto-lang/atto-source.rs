// Exercise production compiler output, not the host lifetime model alone.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
assert.equal(process.argv.length,3);
const compiler=realpathSync(process.argv[2]);
const decl='define class C as pub let int value = 21; end define class D as pub let int value = 22; end fnc choose<T, lt! a>(bool first, Borrow<T, lt=a> x, Borrow<T, lt=a> y): Borrow<T, lt=a> { if first { return x; } return y; }';
const source=body=>decl+' pub fnc main(): int { '+body+' }';
const owners='val x = new C(); let mut y = new C(); set y.value <- 22; ';
const single=(signature,body)=>'define class Item as pub let int value = 21; end '+signature+
 ' pub fnc main(): int { let mut x = new Item(); '+body+' }';
const identity='fnc view<lt! a>(Borrow<Item, lt=a> x): Borrow<Item, lt=a> { return x; }';
const field='fnc field_of(Item item): Borrow<int> { return item.value; }';
const second='fnc second<lt! a, lt! b>(Borrow<Item, lt=a> x, Borrow<Item, lt=b> y): Borrow<Item, lt=b> { return y; }';
const two='let mut y = new Item(); set y.value <- 42; return second(x, y).value;';
const inferred='fnc view(Item item): Borrow<Item> { return item; }';
const forward=inferred+' fnc forward<lt! a>(Borrow<Item, lt=a> item): Borrow<Item, lt=a> { return view(item); }';
const good=[
 ['forwarded_last_read',single(forward,'val v = forward(x); val old = v.value; set x.value <- 22; return old + x.value - 1;'),42n],
 ['named_right',single(second,two),42n],
 ['inferred_field',single(field,'val n = field_of(x); return n+n;'),42n],
 ['named_last_use',single(identity,'val old = view(x); val n = old.value; x.value = 22; return n+x.value-1;'),42n],
 ['alias_projection',single(identity.replace('lt!', 'lifetime!'),'return view(x).value+x.value;'),42n],
 ['literal_projection',source(owners+'return 2 * choose(true, x, y).value + choose(false, x, y).value - 22;'),42n],
 ['left',source(owners+'val a = choose(true, x, y); return a.value;'),21n],
 ['right',source(owners+'val a = choose(false, x, y); return a.value;'),22n],
 ['both',source(owners+'val a = choose(true, x, y); val b = choose(false, x, y); return 2 * a.value + b.value - 22;'),42n],
 ['same_shared_owner',source('val x = new C(); val a = choose(false, x, x); return a.value + x.value;'),42n],
 ['alpha_renamed',source(owners+'val a = choose(false, x, y); return a.value;').replaceAll('lt! a','lt! region').replaceAll('lt=a','lt=region'),22n],
];
const bad=[
 ['forwarded_live_write',single(forward,'val v = forward(x); set x.value <- 22; return v.value;'),/E_BORROW:/],
 ['forwarded_live_drop',single(forward,'val v = forward(x); drop! x; return v.value;'),/E_BORROW:/],
 ['wrong_origin',single(second.replace('return y;', 'return x;'),two),/E_LIFETIME:/],
 ['live_field_write',single(field,'val n = field_of(x); set x.value <- 1; return n;'),/E_BORROW:/],
 ['live_drop',single(identity,'val v = view(x); drop! x; return v.value;'),/E_BORROW:/],
 ['owned_escape',single('fnc steal(Item c): Item { return c; }','return steal(x).value;'),/E_BORROW:/],
 ['different_nominal',source('val x = new C(); val y = new D(); val a = choose(true, x, y); return a.value;')],
 ['dynamic_selector',source('val x = new C(); val y = new C(); val a = choose(x.value == 21, x, y); return a.value;')],
 ['post_loan_write',source('val x = new C(); let mut y = new C(); val a = choose(true, x, y); set y.value <- 22; return a.value;')],
 ['borrow_as_owner',source('val x = new C(); val y = new C(); val a = choose(true, x, y); val b = choose(false, x, a); return b.value;')],
 ['escaping_return',source('val x = new C(); val y = new C(); val a = choose(true, x, y); return a;')],
 ['changed_body',source(owners+'val a = choose(true, x, y); return a.value;').replace('if first { return x; }','if first { return y; }')],
];
const digest=b=>createHash('sha256').update(b).digest('hex');
for(const [name,text,expected,diagnostic] of [...good,...bad.map(([n,s,code])=>[n,s,null,code])]){
 const dir=mkdtempSync(join(tmpdir(),'atto-shared-return-'));
 try{
  const input=join(dir,'main.atto'),output=join(dir,'main.wasm');
  writeFileSync(input,text);
  const p=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
  assert.ok(!p.error&&!p.signal,'compiler infrastructure failure');
  if(expected===null){
   assert.equal(p.status,1,p.stderr);
   assert.match(p.stderr,diagnostic ?? /E_LIFETIME_[A-Z_]+/);
   assert.equal(existsSync(output),false);
   console.log(JSON.stringify({name,source_sha256:digest(text),status:'rejected',diagnostic:p.stderr.trim().slice(0,500)}));
  }else{
   assert.equal(p.status,0,p.stderr);
   const bytes=readFileSync(output),mod=new WebAssembly.Module(bytes);
   assert.deepEqual(WebAssembly.Module.imports(mod),[]);
   const guest=new WebAssembly.Instance(mod,{});
   assert.equal(guest.exports.main(),expected);
   assert.equal(guest.exports.panic_code.value,0);
   console.log(JSON.stringify({name,source_sha256:digest(text),artifact_sha256:digest(bytes),status:'executed',value:String(expected)}));
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log(`SHARED_RETURN_GUEST_PASS executed=${good.length} rejected=${bad.length}`);
