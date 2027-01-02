// Runs native-compiler-generated Wasm guests for all currently implemented callable forms.
// In particular, this checks *execution* rather than just compiler acceptance.
import assert from 'node:assert/strict';
import { readFile, writeFile, mkdtemp, rm, stat, lstat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const fixtures = [
  '165-callable-five-function-forms.atto',
  '166-callable-five-routine-forms.atto',
  '167-callable-five-inline-method-forms.atto',
  '168-callable-end-nested-arg-commas.atto',
  '173-class-mtd-executable.atto',
];
const negative = [
  '39-end-form-body.atto',
  '165-callable-trailing-comma.atto',
  '166-callable-colon-colon-brace.atto',
  '167-callable-brace-comma.atto',
  '168-callable-nested-brace-comma.atto',
  '169-callable-colon-arrow-end.atto',
];
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64','actor_spawn','actor_send']);
const imports = {
  atto: {
    print_i64: () => { throw Error('unexpected printing'); },
    print_bool: () => { throw Error('unexpected printing'); },
    print_str: () => { throw Error('unexpected printing'); },
    print_newline: () => { throw Error('unexpected printing'); },
    print_f64: () => { throw Error('unexpected printing'); },
    actor_spawn: () => { throw Error('unexpected actor spawn'); },
    actor_send: () => { throw Error('unexpected actor send'); },
  }
};
const run = (source, out) => spawnSync(attoc, [source, '-o', out], { encoding: 'utf8', timeout: 30_000, maxBuffer: 1 << 20 });
const work = await mkdtemp(join(tmpdir(), 'atto-callable-'));
try {
  for (const name of fixtures) {
    const path = fileURLToPath(new URL('./fixtures/pass/' + name, import.meta.url));
    const source = await readFile(path, 'utf8');
    const want = source.match(/^\/\/ expect-exit: (\d+)/m)?.[1];
    assert.ok(want, name + ': expected exit header missing');
    const out = join(work, name + '.wasm');
    const built = run(path, out);
    assert.equal(built.status, 0, name + ': attoc failed: ' + built.stderr);
    const wasm = await readFile(out);
    assert.ok(WebAssembly.validate(wasm), name + ': invalid guest');
    const module = new WebAssembly.Module(wasm);
    for (const imp of WebAssembly.Module.imports(module)) {
      assert.equal(imp.module, 'atto', name + ': wrong import module');
      assert.ok(allowed.has(imp.name), name + ': unexpected import ' + imp.name);
    }
    const guest = new WebAssembly.Instance(module, imports);
    const actual = guest.exports.main();
    assert.equal(actual, BigInt(want), name + ': wrong guest return value');
    assert.equal(guest.exports.panic_code.value, 0, name + ': unexpected panic');
    console.log('PASS guest execution', name, String(actual));
  }
  // Five result annotations, with one inferred scalar parameter, must
  // lower to identical Wasm and execute with no host imports.
  for (const [arity, heads, args] of [
    [0, ['|| : int -> 42','|| => int -> 42','|| (: int) -> 42','|| (=> int) -> 42','-> <int> 42','-> (int) 42','|| -> 42 as <int>','|| -> { return 42; } as <int>',
         '-> int { return 42; }','-> (int) { return 42; }'], ''],
    [1, ['|x| : int -> x+1','|x| => int -> x+1','|x| (: int) -> x+1','|x| (=> int) -> x+1','|x| -> <int> x+1',
         '|x| -> (int) x+1','|x| -> int { return x+1; }','|x| -> x+1 as <int>','|x| -> { return x+1; } as <int>'], '41'],
  ]) {
    let baseline;
    for (const [index, head] of heads.entries()) {
      const source = join(work, 'result-annotation-'+arity+'-'+index+'.atto');
      const out = source+'.wasm';
      await writeFile(source, 'pub fnc main():int { val f = '+head+'; return f('+args+'); }');
      const built = run(source,out);
      assert.equal(built.status,0,head+': '+built.stderr);
      const bytes = await readFile(out);
      assert.ok(WebAssembly.validate(bytes),head);
      if (baseline) assert.deepEqual(bytes,baseline,head+': byte drift');
      else baseline=bytes;
      const module = new WebAssembly.Module(bytes);
      assert.deepEqual(WebAssembly.Module.imports(module), [], head);
      const guest = new WebAssembly.Instance(module,{});
      assert.equal(guest.exports.main(),42n,head);
      assert.equal(guest.exports.panic_code.value,0,head);
      console.log('PASS result annotation guest',arity,head);
    }
  }
  // Owner-approved leading result spellings: actual source -> checked
  // scalar callable -> Wasm guest, with varied answers and explicit types.
  for (const [id, declaration, call, expected] of [
    ['angle', 'const f = <int> |int x| -> x * 2;', 'f(21)', 42n],
    ['bullet', 'const f = int • |int x| -> x * 2;', 'f(13)', 26n],
    ['name-first', 'const f = <int> |x: int| -> x - 3;', 'f(20)', 17n],
    ['nullary-angle', 'const f = <int> || -> 31;', 'f()', 31n],
    ['nullary-bullet', 'const f = int • || -> 19;', 'f()', 19n],
    ['block', 'const f = int • |int x| -> { return x * 2; };', 'f(9)', 18n],
    ['mixed-params', 'const f = <int> |int x, y: int| -> x - y;', 'f(20,3)', 17n],
    ['explicit-binding', 'val f: fnc(int)->int = int • |int x| -> x+1;', 'f(41)', 42n],
    ['nested-ascription', 'const f = <int> |int x| -> (x as <int>) + 1;', 'f(41)', 42n],
  ]) {
    const source = join(work,'leading-result-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+declaration+' return '+call+'; }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    const guest = new WebAssembly.Instance(module,{}).exports;
    assert.equal(guest.main(),expected,id);
    assert.equal(guest.panic_code.value,0,id);
  }
  // Byte equality against the existing explicit callable contract.
  {
    let baseline;
    for (const [i, decl] of [
      'const f: fnc(int)->int = |x| : int -> x*2;',
      'const f = <int> |int x| -> x*2;',
      'const f = int • |int x| -> x*2;',
    ].entries()) {
      const source = join(work,'leading-result-equivalence-'+i+'.atto');
      const out = source+'.wasm';
      await writeFile(source,'pub fnc main():int { '+decl+' return f(21); }');
      const built = run(source,out);
      assert.equal(built.status,0,decl+': '+built.stderr);
      const bytes = await readFile(out);
      if (baseline) assert.deepEqual(bytes,baseline,decl);
      else baseline = bytes;
      const guest = new WebAssembly.Instance(new WebAssembly.Module(bytes),{}).exports;
      assert.equal(guest.main(),42n);
      assert.equal(guest.panic_code.value,0);
    }
  }
  for (const [id, decl, call, diagnostic] of [
    ['angle-mismatch','const f = <bool> |int x| -> x*2;', 'f(21)', 'E_TYPE'],
    ['bullet-mismatch','const f = int • |int x| -> true;', 'f(21)', 'E_TYPE'],
    ['wrong-argument','const f = <int> |int x| -> x*2;', 'f(true)', 'E_TYPE'],
    ['void-param','const f = int • |void x| -> 42;', 'f(21)', 'E_UNSUPPORTED_TYPE'],
    ['duplicate-param','const f = <int> |int x,int x| -> x;', 'f(21,21)', 'E_DUPLICATE'],
    ['head-duplicate','const f = int • |int x| : int -> x;', 'f(21)', 'E_SYNTAX'],
    ['angle-duplicate','const f = <int> |int x| -> <int> x;', 'f(21)', 'E_SYNTAX'],
    ['tail-duplicate','const f = int • |int x| -> x as <int>;', 'f(21)', 'E_SYNTAX'],
    ['binding-conflict','val f: fnc(bool)->int = <int> |int x| -> x;', 'f(21)', 'E_TYPE'],
    ['missing-pipes','const f = <int> (int x) -> x;', 'f(21)', 'E_SYNTAX'],
    ['fallthrough','const f = int • |int x| -> {};', 'f(21)', 'E_RETURN'],
    ['generic-outside-profile','const f = <List<int>> |int x| -> [x];', 'f(21)', 'E_UNSUPPORTED_TYPE'],
  ]) {
    const source = join(work,'leading-result-reject-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+decl+' return '+call+'; }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.signal,null,id);
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.ok(built.stderr.includes(diagnostic),id+': '+built.stderr);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // Shared scalar callable witnesses with LLVM #1198. Vary result values
  // so a hardcoded successful return cannot satisfy the qualification.
  for (const [id, body, expected] of [
    ['zero','42 - 42',0n],
    ['seventeen','20 - 3',17n],
    ['twenty-nine','3 + 2 * 13',29n],
    ['grouped-precedence','(3 + 2) * 13',65n],
    ['signed-negation','-(-19)',19n],
    ['nested-subtraction','100 - (70 - 1)',31n],
    ['maximum-subtraction','9223372036854775807 - 9223372036854775796',11n],
  ]) {
    const source = join(work,'shared-closed-scalar-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f = -> '+body+'; return f(); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  // Native OS process status and Wasm guest i64 are different boundaries.
  // The guest must preserve the full value, not apply the native status map.
  for (const [id, body, expected] of [
    ['255','255',255n],
    ['256','256',256n],
    ['negative','-1',-1n],
    ['high32','4294967296',4294967296n],
    ['maximum','9223372036854775807',9223372036854775807n],
    ['minimum','-9223372036854775807 - 1',-9223372036854775808n],
  ]) {
    const source = join(work,'raw-i64-boundary-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f = -> '+body+'; return f(); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  // Shared checked multiply boundary matrix. The checked callable body has
  // parameters, so overflow is a runtime event, not an explicit constexpr.
  const mulMin = -(1n << 63n), mulMax = -mulMin - 1n;
  const mulPairs = [
    [0n,mulMin], [mulMin,0n], [-1n,mulMin], [mulMin,-1n],
    [mulMin,1n], [1n,mulMin], [mulMax,-1n], [mulMax,2n],
    [3037000499n,3037000499n], [3037000500n,3037000500n],
    [-3037000500n,3037000500n], [-3037000499n,3037000499n],
    [4294967296n,4294967296n], [-4294967296n,4294967296n],
    [7n,-6n], [-7n,-6n],
  ];
  const mulSourceInt = n => n === mulMin ? '(-9223372036854775807 - 1)' : String(n);
  for (const [id,[a,b]] of mulPairs.entries()) {
    const source = join(work,'quotient-mul-boundary-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f: fnc(int,int)->int = |x,y| : int -> x*y; return f('+mulSourceInt(a)+','+mulSourceInt(b)+'); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),String(id));
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],String(id));
    const guest = new WebAssembly.Instance(module,{}).exports;
    const expected = a*b;
    if (expected < mulMin || expected > mulMax) {
      assert.throws(() => guest.main(), WebAssembly.RuntimeError, String(id));
      assert.equal(guest.panic_code.value,1,String(id));
    } else {
      assert.equal(guest.main(),expected,String(id));
      assert.equal(guest.panic_code.value,0,String(id));
    }
  }
  // Dynamic callable parameters: check arithmetic result and overflow channel.
  // Literal source expressions inside the callable are deliberately avoided
  // for the overflowing operation, so constant-fold rejection is not a pass.
  for (const [id, body, args, expected] of [
    ['add-ok','x + y','40,2',42n],
    ['sub-order','x - y','20,3',17n],
    ['sub-reverse','x - y','3,20',-17n],
    ['mul-ok','x * y','7,6',42n],
    ['add-overflow','x + y','9223372036854775807,1',null],
    ['sub-underflow','x - y','(-9223372036854775807-1),1',null],
    ['mul-overflow','x * y','9223372036854775807,2',null],
    ['mul-min-zero','x * y','(-9223372036854775807-1),0',0n],
  ]) {
    const source = join(work,'callable-dynamic-checked-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f: fnc(int,int)->int = |x,y| -> '+body+'; return f('+args+'); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.signal,null,id+': compiler terminated by signal');
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.panic_code.value,0,id);
    if (expected === null) {
      assert.throws(()=>guest.exports.main(),WebAssembly.RuntimeError,id);
      assert.equal(guest.exports.panic_code.value,1,id+': overflow panic identity');
    } else {
      assert.equal(guest.exports.main(),expected,id);
      assert.equal(guest.exports.panic_code.value,0,id);
    }
    console.log('PASS dynamic checked callable guest',id);
  }
  // Eight-parameter witness shared with native LLVM #1203. The last
  // two positions carry full-width values, not narrowed process statuses.
  {
    const source = join(work,'callable-eight-parameter.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f: fnc(int,int,int,int,int,int,int,int)->int = |a,b,c,d,e,k,g,h| -> g-h; return f(1,2,3,4,5,6,9223372036854775807,9223372036854775796); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,0,built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes));
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),11n);
    assert.equal(guest.exports.panic_code.value,0);
  }
  // Shared computed scalar argument witnesses; no host result substitution.
  for (const [id, body, args, expected] of [
    ['single','x','40+2',42n],
    ['ordered','x-y','3*7,1+3',17n],
    ['reverse','y-x','1+3,3*7',17n],
    ['nested','x-y','(3+2)*13,2*17',31n],
    ['minzero','x*y','-9223372036854775807-1,0',0n],
    ['signed','-x','-(10+9)',19n],
  ]) {
    const unary = id === 'single' || id === 'signed';
    const source = join(work,'computed-callable-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f: fnc('+ (unary?'int':'int,int') +')->int = |'+(unary?'x':'x,y')+'| -> '+body+'; return f('+args+'); }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.signal,null);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  // Recover the unique nullary coverage from #890 on the current parser.
  for (const [id, head] of [
    ['prefix','-> 42'],
    ['prefix-block','-> { return 42; }'],
    ['rust','|| { return 42; }'],
    ['rust-trivia','|| /* comment */ { return 42; }'],
    ['kotlin','{ -> return 42; }'],
    ['explicit','|| -> 42'],
  ]) {
    const source = join(work, 'nullary-recovery-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source, 'pub fnc main():int { val f = '+head+'; return f(); }');
    const built = run(source,out);
    assert.equal(built.status,0,id+': '+built.stderr);
    const module = new WebAssembly.Module(await readFile(out));
    assert.deepEqual(WebAssembly.Module.imports(module), [], id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),42n,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  for (const [id, head, args] of [
    ['wrong-arity','-> 42','1'],
    ['spaced-pipes','| | { return 42; }',''],
    ['no-arrow-expression','|| 42',''],
    ['no-arrow-parameter','|x| { return x; }','42'],
  ]) {
    const source = join(work, 'nullary-reject-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source, 'pub fnc main():int { val f = '+head+'; return f('+args+'); }');
    const built = run(source,out);
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.match(built.stderr,/E_[A-Z_]+/);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // A grouped operand must retain its infix continuation rather than be
  // reclassified as a parenthesized result annotation.
  for (const [id, body, arg] of [
    ['group-add','(x) + 1','41'],
    ['group-subtract','(x) - 1','43'],
    ['group-product','(x) * 2','21'],
    ['group-whole','(x + 1)','41'],
    ['typed-whole','<int> (x + 1)','41'],
  ]) {
    const source = join(work, 'lambda-group-boundary-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source, 'pub fnc main():int { val f: fnc(int)->int = |x| -> '+body+'; return f('+arg+'); }');
    const built = run(source,out);
    assert.equal(built.status,0,id+': '+built.stderr);
    const module = new WebAssembly.Module(await readFile(out));
    assert.deepEqual(WebAssembly.Module.imports(module), [], id);
    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),42n,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  // Reject an invalid result annotation rather than dropping it and
  // lowering only the body. No artifact may survive rejection.
  for (const [id, head] of [
    ['bad-grouped-type','-> (1 + 2) 42'],
    ['missing-angle-close','-> <int 42'],
    ['wrong-angle-result','-> <bool> 42'],
    ['wrong-grouped-result','-> (bool) 42'],
    ['missing-angle-body','-> <int>'],
    ['group-colon-empty','|| (: ) -> 42'],
    ['group-fat-empty','|| (=> ) -> 42'],
    ['group-fat-unclosed','|| (=> int -> 42'],
    ['group-colon-duplicate','|| : int (: int) -> 42'],
    ['group-fat-duplicate','|| (=> int) => int -> 42'],
    ['group-colon-mismatch','|| (: bool) -> 42'],
    ['group-fat-mismatch','|| (=> int) -> true'],
    ['postfix-wrong-type','|| -> true as <int>'],
    ['postfix-missing-close','|| -> 42 as <int'],
    ['postfix-duplicate-head','|| (: int) -> 42 as <int>'],
    ['postfix-duplicate-tail','|| -> 42 as <int> as <int>'],
    ['postfix-block-fallthrough','|| -> {} as <int>'],
  ]) {
    const source = join(work, 'lambda-annotation-reject-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source, 'pub fnc main():int { val f = '+head+'; return f(); }');
    const built = run(source,out);
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.match(built.stderr,/E_[A-Z_]+/,id+': missing compiler diagnostic');
    await assert.rejects(stat(out),{code:'ENOENT'},id+': rejected source emitted an artifact');
  }
  // Immutable source values may be captured by a val callable. Const
  // callable declarations still require a closed, capture-free body.
  for (const [id, body, expected] of [
    ['const-source','const offset = 10; val f = |x| -> x+offset; return f(32);',42n],
    ['computed-source','val offset = 2*5; val f = |x| -> x+offset; return f(32);',42n],
    ['computed-argument','const offset = 10; val f = |x| -> x+offset; return f(4*8);',42n],
    ['computed-both','val offset = 2*5; val f = |x| -> x+offset; return f(4*8);',42n],
    ['two-computed-arguments','const offset = 3; val f = |x,y| -> x-y+offset; return f(3*7,1+3);',20n],
    ['computed-negative','const offset = 10; val f = |x| -> offset-x; return f(-(10+9));',29n],
    ['chained-source','const a = 10; val b = a+2; val f = |x| -> b+x; return f(30);',42n],
    ['ordered','const a = 20; const b = 3; val f = |x| -> b-a+x; return f(34);',17n],
    ['repeated-capture','const offset = 10; val f = |x| -> offset+x+offset; return f(22);',42n],
    ['repeated-call','const offset = 10; val f = |x| -> x+offset; return f(1)+f(21);',42n],
    ['parameter-shadow','const x = 99; val f = |x| -> x+1; return f(41);',42n],
    ['full-width','const offset = 9223372036854775807; val f = |x| -> offset-x; return f(9223372036854775796);',11n],
    ['definition-snapshot','const offset = 10; val f = |x| -> x+offset; if true { val offset = 99; return f(32); } return 0;',42n],
  ]) {
    const source = join(work,'immutable-capture-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+body+' }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.signal,null);
    assert.equal(built.status,0,id+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),id);
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],id);
    assert.ok(WebAssembly.Module.exports(module).every(e=>e.kind!=='memory'&&e.kind!=='table'),id);
    // Reject even unexported linear memory/table sections. Wasm.validate
    // already checks structural validity; this is a restrictive profile gate.
    const allowedSections = new Set([0,1,3,6,7,10]);
    let cursor=8;
    while(cursor<bytes.length) {
      const section=bytes[cursor++];
      assert.ok(allowedSections.has(section),id+': forbidden section '+section);
      let length=0,done=false;
      for(let shift=0;shift<=28;shift+=7) {
        assert.ok(cursor<bytes.length,id+': truncated section length');
        const v=bytes[cursor++];
        assert.ok(shift!==28||v<=15,id+': section size overflow');
        length+=(v&127)*2**shift;
        if(!(v&128)){done=true;break;}
      }
      assert.ok(done&&length<=bytes.length-cursor,id+': section outside module');
      cursor+=length;
    }

    const guest = new WebAssembly.Instance(module,{});
    assert.equal(guest.exports.main(),expected,id);
    assert.equal(guest.exports.panic_code.value,0,id);
  }
  for (const [id,body] of [
    ['mutable-source','let offset = 10; val f = |x| -> x+offset; return f(32);'],
    ['forward-source','val f = |x| -> x+offset; const offset = 10; return f(32);'],
    // A const callable may capture only a preceding const int literal.
    ['const-callable','const offset = 5+5; const f = |x| -> x+offset; return f(32);'],
    ['typed-closed','const offset = 10; val f: fnc(int)->int = |x| -> x+offset; return f(32);'],
  ]) {
    const source = join(work,'immutable-capture-reject-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+body+' }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.signal,null);
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.match(built.stderr,/E_CAPTURE/);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // Captureless inferred const callables share the same static lowering as
  // val. No callable object, table dispatch, or runtime capture is needed.
  for (const [id, head, args] of [
    ['nullary','-> 42',''],
    ['block','-> (int) { return 42; }',''],
    ['unary','|x| -> <int> x + 1','41'],
    ['ordered','|x,y| -> (int) x*10+y','4,2'],
  ]) {
    let baseline;
    for (const binding of ['val','const']) {
      const source = join(work,'inferred-closed-'+id+'-'+binding+'.atto');
      const out = source+'.wasm';
      await writeFile(source,'pub fnc main():int { '+binding+' f = '+head+'; return f('+args+'); }');
      const built = run(source,out);
      assert.ifError(built.error);
      assert.equal(built.status,0,id+': '+built.stderr);
      const bytes = await readFile(out);
      if (baseline) assert.deepEqual(bytes,baseline,id+': const/val artifact drift');
      else baseline = bytes;
      const module = new WebAssembly.Module(bytes);
      assert.deepEqual(WebAssembly.Module.imports(module),[],id);
      const guest = new WebAssembly.Instance(module,{});
      assert.equal(guest.exports.main(),42n,id);
      assert.equal(guest.exports.panic_code.value,0,id);
    }
  }
  for (const [id, body, diagnostic] of [
    ['const-capture','val offset = 2; const f = |x| -> x+offset; return f(40);','E_CAPTURE'],
    // A const callable may capture only preceding const int literals; computed
    // sources need a capturing val with a definition-site scalar snapshot.
    ['immutable-capture','const offset = 5+5; const f = |x| -> x+offset; return f(32);','E_CAPTURE'],
    ['capture-repeat','const offset = 5+5; const f = |x| -> offset+x+offset; return f(22);','E_CAPTURE'],
    ['capture-two','const a = 4*5; const b = 3; const f = |x| -> b-a+x; return f(34);','E_CAPTURE'],
  ]) {
    const source = join(work,'inferred-closed-reject-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+body+' }');
    const built = run(source,out);
    assert.ifError(built.error);
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.ok(built.stderr.includes(diagnostic),id+': '+built.stderr);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // A lambda can also be a value: a let binding, or a second name.
  for (const [id, body] of [
    ['mutable-binding','let f = -> 42; return f();'],
    ['second-name','const f = -> 42; val g = f; return g();'],
  ]) {
    const source = join(work,'function-value-'+id+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { '+body+' }');
    const built = run(source,out);
    assert.equal(built.status,0,id+': '+built.stderr);
    const guest = new WebAssembly.Instance(new WebAssembly.Module(await readFile(out)),{});
    assert.equal(guest.exports.main(),42n,id);
  }
  // Separately compile and execute each current-main intrinsic spelling.
  for (const [index,sig,lambda,args,tuple] of [
    [0,'fnc(int,int)->int','|a,b| : int -> a+b','20,22','(20,22)'],
    [1,'fnc(int,bool)->int','|a,b| : int -> a+2','40,true','(40,true)'],
    [2,'fnc(int)->int','|a| : int -> a+2','40','(40,)'],
    [3,'fnc()->int','|| : int -> 42','','()'],
  ]) {
    for (const binding of ['val','const']) {
      let baseline;
      for (const [form,expression] of [
        ['direct','f('+args+')'],
        ['call','f.call('+args+')'],
        ['apply','f.apply('+tuple+')'],
      ]) {
        const source = join(work,'intrinsic-'+index+'-'+binding+'-'+form+'.atto');
        const out = source+'.wasm';
        await writeFile(source,'pub fnc main():int { '+binding+' f: '+sig+' = '+lambda+'; return '+expression+'; }');
        const built = run(source,out);
        assert.equal(built.status,0,source+': '+built.stderr);
        const bytes = await readFile(out);
        assert.ok(WebAssembly.validate(bytes),source);
        if (baseline) assert.deepEqual(bytes,baseline,source+': byte drift');
        else baseline=bytes;
        const module = new WebAssembly.Module(bytes);
        for (const imp of WebAssembly.Module.imports(module)) {
          assert.equal(imp.module,'atto');
          assert.ok(allowed.has(imp.name));
        }
        const guest = new WebAssembly.Instance(module,imports);
        assert.equal(guest.exports.main(),42n,source);
        assert.equal(guest.exports.panic_code.value,0,source);
        console.log('PASS callable guest',index,binding,form);
      }
    }
  }
  for (const [index,expression,diagnostic] of [
    [0,'f.call(20)','E_ARITY'],
    [1,'f.apply((20,true))','E_TYPE'],
    [2,'f.apply((20,))','E_ARITY'],
    [3,'f.apply([20,22])','E_UNSUPPORTED'],
    [4,'f.bind(20)','E_UNSUPPORTED'],
  ]) {
    const source = join(work,'intrinsic-negative-'+index+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'pub fnc main():int { val f: fnc(int,int)->int = |a,b| : int -> a+b; return '+expression+'; }');
    const built = run(source,out);
    assert.equal(built.status,1,source+': '+built.stderr);
    assert.ok(built.stderr.includes(diagnostic),source+': '+built.stderr);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // Sibling closures share no environment storage. Test the identical
  // compiler output with each intrinsic independently and in combination.
  const siblings = 'pub fnc main():int { val offset = 2; val plus = |n| : int -> n+offset; val double: fnc(int)->int = |n| : int -> n*2; val seven: fnc()->int = || : int -> 7; return ';
  let siblingBaseline;
  for (const [form,expression] of [
    ['direct','plus(3)+double(15)+seven()'],
    ['call','plus.call(3)+double.call(15)+seven.call()'],
    ['apply','plus(3)+double.apply((15,))+seven.apply(())'],
    ['mixed','plus.call(3)+double.apply((15,))+seven.call()'],
  ]) {
    const source = join(work,'sibling-'+form+'.atto');
    const out = source+'.wasm';
    await writeFile(source,siblings+expression+'; }');
    const built = run(source,out);
    assert.equal(built.status,0,source+': '+built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),source);
    if (siblingBaseline) assert.deepEqual(bytes,siblingBaseline,source+': byte drift');
    else siblingBaseline = bytes;
    const module = new WebAssembly.Module(bytes);
    for (const imp of WebAssembly.Module.imports(module)) {
      assert.equal(imp.module,'atto');
      assert.ok(allowed.has(imp.name));
    }
    const guest = new WebAssembly.Instance(module,imports);
    assert.equal(guest.exports.main(),42n,source);
    assert.equal(guest.exports.panic_code.value,0,source);
    console.log('PASS sibling callable guest',form);
  }
  for (const [index,expression] of [
    [0,'later(1)'],
    [1,'later.call(1)'],
    [2,'later.apply((1,))'],
    [3,'later'],
  ]) {
    const source = join(work,'sibling-negative-'+index+'.atto');
    const out = source+'.wasm';
    await writeFile(source,'fnc later(int n):int { return n*100; } pub fnc main():int { val first = |n| : int -> '+expression+'; val later = |n| : int -> n+1; return first(1)+later(1); }');
    const built = run(source,out);
    assert.equal(built.status,1,source+': '+built.stderr);
    assert.ok(built.stderr.includes('E_UNSUPPORTED'),source+': '+built.stderr);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  // Noncommutative guest proves Record name association, not just arity.
  for (const [id, call, want] of [
    ['direct', 'f(4,2)', 42n],
    ['named-forward', 'f.apply({x:4,y:2})', 42n],
    ['named-reverse', 'f.apply({y:2,x:4})', 42n],
    ['named-reverse-values', 'f.apply({y:4,x:2})', 24n],
    ['named-equals', 'f.apply({y=2,x:4,})', 42n],
    ['named-pair-field', 'f.apply({y:=2,x:=4})', 42n],
    ['named-pair-mixed', 'f.apply({y:=4,x=2,})', 24n],
  ]) {
    const source = join(work, 'record-apply-' + id + '.atto');
    const out = source + '.wasm';
    await writeFile(source, 'pub fnc main():int { val f: fnc(int,int)->int = |x,y| : int -> x*10+y; return ' + call + '; }');
    const built = run(source, out);
    assert.equal(built.status, 0, id + ': ' + built.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes));
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const guest = new WebAssembly.Instance(module, {});
    assert.equal(guest.exports.main(), want);
    assert.equal(guest.exports.panic_code.value, 0);
  }
  for (const [id, call, diagnostic] of [
    ['missing', 'f.apply({x:4})', 'E_ARITY'],
    ['unknown', 'f.apply({x:4,z:2})', 'E_NAMED_ARG'],
    ['duplicate', 'f.apply({x:4,x:2})', 'E_DUPLICATE'],
    ['duplicate-pair-field', 'f.apply({x:=4,x:=2})', 'E_DUPLICATE'],
    ['noncontiguous-pair', 'f.apply({x : =4,y:=2})', 'E_SYNTAX'],
    ['type', 'f.apply({x:4,y:true})', 'E_TYPE'],
    ['effect-order-gated', 'f.apply({y:1+1,x:4})', 'E_UNSUPPORTED'],
  ]) {
    const source = join(work, 'record-apply-reject-' + id + '.atto');
    const out = source + '.wasm';
    await writeFile(source, 'pub fnc main():int { val f: fnc(int,int)->int = |x,y| : int -> x*10+y; return ' + call + '; }');
    const built = run(source, out);
    assert.equal(built.status, 1, id + ': ' + built.stderr);
    assert.match(built.stderr, new RegExp('\\b' + diagnostic + '\\b'));
    await assert.rejects(stat(out), {code:'ENOENT'});
  }
  // Named fnc stage proof: actual compiler and bounded separate Wasm process.
  // The expensive fib(55) source is compiled in Rust tests, not run in smoke CI.
  const namedStage = n => 'pub fnc main(): int { return '+n+' |> fnc fib(int v): int { ^ match v over on 0 -> 0, on 1 -> 1, on _ -> fib(v - 2) + fib(v - 1) end }; }';
  const namedCases = [
    ['zero',namedStage(0),'0'],
    ['one',namedStage(1),'1'],
    ['ten',namedStage(10),'55'],
    ['twenty',namedStage(20),'6765'],
    ['semicolon',namedStage(10).replace(' end }',' end; }'),'55'],
    ['homonym','fnc fib(int v): int { return 999; } '+namedStage(10),'55'],
    ['two-identities','pub fnc main(): int { return 1 |> fnc f(int v): int { return v+2; } |> fnc f(int v): int { return v*14; }; }','42'],
    ['max-i64','pub fnc main(): int { return 0 |> fnc f(int v): int { ^ match v over on 0 -> 9223372036854775807, on _ -> f(v-1)+1 end }; }','9223372036854775807'],
    ['recursive-overflow','pub fnc main(): int { return 1 |> fnc f(int v): int { ^ match v over on 0 -> 9223372036854775807, on _ -> f(v-1)+1 end }; }','overflow'],
    ['stack-quota','pub fnc main(): int { return 2048 |> fnc f(int v): int { return f(v-1); }; }','stack'],
  ];
  for(const [id,src,want] of namedCases) {
    const source=join(work,'named-stage-'+id+'.atto'),out=source+'.wasm';
    await writeFile(source,src);
    const built=run(source,out);
    assert.equal(built.error,undefined,id+': compile subprocess failure');
    assert.equal(built.status,0,id+': '+built.stderr);
    const worker=`import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[1]);if(!WebAssembly.validate(bytes))throw Error('invalid Wasm');
const m=new WebAssembly.Module(bytes);if(WebAssembly.Module.imports(m).length)throw Error('unexpected host imports');
const i=new WebAssembly.Instance(m,{});
try{const n=i.exports.main();if(typeof n!=='bigint'||i.exports.panic_code.value!==0)throw Error('wrong result ABI');console.log(String(n));}
catch(e){if(!(e instanceof WebAssembly.RuntimeError))throw e;const code=i.exports.panic_code.value;if(code===6)console.log('stack');else if(code===1)console.log('overflow');else throw e;}`;
    const guest=spawnSync(process.execPath,['--input-type=module','-e',worker,out],{encoding:'utf8',timeout:5000,maxBuffer:1<<20});
    assert.equal(guest.error,undefined,id+': guest subprocess failure');
    assert.equal(guest.status,0,id+': '+guest.stderr);
    assert.equal(guest.signal,null,id+': unexpected guest signal');
    assert.equal(guest.stderr,'',id+': unexpected guest stderr');
    assert.equal(guest.stdout,want+'\n',id+': wrong guest result');
    console.log('PASS named recursive guest',id,want);
  }
  // Observe the real upstream effect, not just its returned scalar. Two
  // successful invocations on one instance must restore recursive depth.
  {
    const source=join(work,'named-stage-once.atto'),out=source+'.wasm';
    await writeFile(source,`fnc upstream(): int { stdio.println(7); return 10; }
pub fnc main(): int {
    return upstream() |> fnc fib(int v): int {
        ^ match v over on 0 -> 0, on 1 -> 1, on _ -> fib(v-2)+fib(v-1) end
    };
}`);
    const built=run(source,out);
    assert.equal(built.error,undefined);
    assert.equal(built.signal,null);
    assert.equal(built.status,0,built.stderr);
    const worker=`import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const b=readFileSync(process.argv[1]);assert.ok(WebAssembly.validate(b));
const m=new WebAssembly.Module(b);
const declared=WebAssembly.Module.imports(m).map(x=>x.module+'.'+x.name).sort();
assert.deepEqual(declared,['atto.print_i64','atto.print_newline']);
const events=[];
const i=new WebAssembly.Instance(m,{atto:{print_i64:v=>{assert.equal(typeof v,'bigint');events.push(String(v));},print_newline:()=>events.push('newline')}});
for(let n=0;n<2;n++){assert.equal(i.exports.main(),55n);assert.equal(i.exports.panic_code.value,0);}
assert.deepEqual(events,['7','newline','7','newline']);
console.log('once-ok');`;
    const guest=spawnSync(process.execPath,['--input-type=module','-e',worker,out],{encoding:'utf8',timeout:5000,maxBuffer:1<<20});
    assert.equal(guest.error,undefined);
    assert.equal(guest.signal,null);
    assert.equal(guest.status,0,guest.stderr);
    assert.equal(guest.stderr,'');
    assert.equal(guest.stdout,'once-ok\n');
    console.log('PASS named recursive guest once-only upstream');
  }
  // The large finite depth control detects quota leaks on success. Merely
  // invoking fib(10) twice would not reveal a leaked 1024-frame counter.
  {
    const source=join(work,'named-stage-depth-restore.atto'),out=source+'.wasm';
    await writeFile(source,'pub fnc main(): int { return 600 |> fnc count(int v): int { ^ match v over on 0 -> 0, on _ -> count(v-1)+1 end }; }');
    const built=run(source,out);
    assert.equal(built.error,undefined);
    assert.equal(built.signal,null);
    assert.equal(built.status,0,built.stderr);
    const worker=`import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const m=new WebAssembly.Module(readFileSync(process.argv[1]));
assert.deepEqual(WebAssembly.Module.imports(m),[]);
const i=new WebAssembly.Instance(m,{});
for(let n=0;n<3;n++){assert.equal(i.exports.main(),600n);assert.equal(i.exports.panic_code.value,0);}
console.log('depth-ok');`;
    const guest=spawnSync(process.execPath,['--input-type=module','-e',worker,out],{encoding:'utf8',timeout:5000,maxBuffer:1<<20});
    assert.equal(guest.error,undefined);
    assert.equal(guest.signal,null);
    assert.equal(guest.status,0,guest.stderr);
    assert.equal(guest.stderr,'');
    assert.equal(guest.stdout,'depth-ok\n');
    console.log('PASS named recursive guest repeated depth restoration');
  }
  for(const [id,src,code] of [
    ['escape','pub fnc main(): int { val x = 1 |> fnc f(int v): int { return v; }; return f(x); }','E_UNBOUND'],
    ['capture','pub fnc main(): int { val x = 1; return 1 |> fnc f(int v): int { return v+x; }; }','E_UNSUPPORTED'],
    ['arity','pub fnc main(): int { return 1 |> fnc f(int v): int { return f(v,v); }; }','E_ARITY'],
  ]) {
    const source=join(work,'named-stage-negative-'+id+'.atto'),out=source+'.wasm';
    await writeFile(source,src);
    const built=run(source,out);
    assert.equal(built.error,undefined,id+': compile infrastructure');
    assert.equal(built.status,1,id+': '+built.stderr);
    assert.match(built.stderr,new RegExp('\\b'+code+':'));
    await assert.rejects(lstat(out),{code:'ENOENT'});
  }
  for (const name of negative) {
    const path = fileURLToPath(new URL('./fixtures/fail/' + name, import.meta.url));
    const source = await readFile(path, 'utf8');
    const want = source.match(/^\/\/ expect-error: (E_\w+)/m)?.[1];
    assert.ok(want, name + ': expected error header missing');
    const output = join(work, name + '.wasm');
    const built = run(path, output);
    assert.equal(built.status, 1, name + ': expected compiler rejection');
    assert.ok(built.stderr.includes(want), name + ': missing ' + want + ': ' + built.stderr);
    await assert.rejects(stat(output), {code:'ENOENT'}, name + ': rejected source emitted an artifact');
    console.log('PASS expected diagnostic', name, want);
  }
} finally {
  await rm(work, { recursive: true, force: true });
}
