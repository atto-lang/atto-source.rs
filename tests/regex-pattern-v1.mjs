import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
const compiler=resolve(process.argv[2]??'target/debug/attoc');
const tmp=mkdtempSync(join(tmpdir(),'regex-guest-'));
const fixture=readFileSync(new URL('../fixtures/regex/mixed-array.atto',import.meta.url),'utf8');
let serial=0,results=0,rejected=0;
function compile(source,expectedError){
  const file=join(tmp,++serial+'.atto'),output=file+'.wasm';
  writeFileSync(file,source);
  const r=spawnSync(compiler,['--regex-pattern-v1',file,'-o',output],{encoding:'utf8',timeout:10000});
  if(expectedError){
    assert.equal(r.status,1,source+r.stderr);
    assert.match(r.stderr,expectedError);
    assert.equal(existsSync(output),false);
    rejected++;
    return;
  }
  assert.equal(r.status,0,source+r.stderr);
  const ordinary=spawnSync(compiler,[file,'-o',output+'.ordinary'],{encoding:'utf8',timeout:10000});
  assert.equal(ordinary.status,0,source+ordinary.stderr);
  assert.deepEqual(readFileSync(output+'.ordinary'),readFileSync(output));
  const wasm=new WebAssembly.Module(readFileSync(output));
  assert.deepEqual(WebAssembly.Module.imports(wasm),[]);
  assert.deepEqual(WebAssembly.Module.exports(wasm),[{name:'classify',kind:'function'}]);
  return new WebAssembly.Instance(wasm).exports.classify;
}
const guest=(p,s)=>'const Regex rx = Regex('+JSON.stringify(p)+'); define pub fnc classify(): int { return match<int> '+JSON.stringify(s)+' over regex! rx -> 1, _ -> 0 end; }';
try {
  // No flag is needed. Check that template punctuation in trivia or
  // literals cannot change selection, and ordinary scalar code still works.
  assert.equal(compile('/* @| */ '+guest('@|a','a'))(),1n);
  const scalar=join(tmp,'scalar.atto'), out=scalar+'.wasm';
  writeFileSync(scalar,'// const Regex x = Regex("a"); regex! x\ndefine pub fnc main(): int { return 13; }');
  const plain=spawnSync(compiler,[scalar,'-o',out],{encoding:'utf8',timeout:10000});
  assert.equal(plain.status,0,plain.stderr);
  assert.equal(new WebAssembly.Instance(new WebAssembly.Module(readFileSync(out))).exports.main(),13n);
  writeFileSync(scalar,fixture);
  for(const args of [['--check',scalar],['--single-source',scalar,'-o',out+'.single']]){
    const r=spawnSync(compiler,args,{encoding:'utf8',timeout:10000});
    assert.equal(r.status,0,r.stderr);
  }
  writeFileSync(scalar,fixture+' return 0;');
  const denied=spawnSync(compiler,[scalar,'-o',out+'.bad'],{encoding:'utf8',timeout:10000});
  assert.equal(denied.status,1);
  assert.equal(existsSync(out+'.bad'),false);
  // atto-platform-conformance/contracts/regex-bang-patterns-v1.json, regex-bang-full
  const examples=[
 [
  "a|ab",
  "ab",
  true
 ],
 [
  "ab|a",
  "ab",
  true
 ],
 [
  "a+?",
  "aaa",
  true
 ],
 [
  "(?:|a)",
  "a",
  true
 ],
 [
  "a*?",
  "",
  true
 ],
 [
  "a*?",
  "aaa",
  true
 ],
 [
  "a|ab",
  "abc",
  false
 ],
 [
  "a+?",
  "ba",
  false
 ],
 [
  "a+",
  "",
  false
 ],
 [
  "😀|😀a",
  "😀a",
  true
 ],
 [
  "😀|😀a",
  "😀b",
  false
 ],
 [
  "é",
  "é",
  false
 ],
 [
  "[a-z]+",
  "abc",
  true
 ],
 [
  "[a-z]+",
  "1abc",
  false
 ]
];
  assert.equal(examples.length,14);
  for(const [pattern,input,expected] of examples){
    assert.equal(compile(guest(pattern,input))(),expected?1n:0n);
    results++;
  }
  const ordered=fixture.replace('-[0-9]+','[0-9]{2}').replace('match<int> s','match<int> first s')
    .replace('ps[2] -> 42,\n    p -> 7','p -> 7,\n    ps[2] -> 42');
  const digits=compile(fixture),first=compile(ordered);
  for(const n of [-(1n<<63n),...Array.from({length:501},(_,i)=>BigInt(i-250)),(1n<<63n)-1n]){
    assert.equal(digits(n),n<0n?7n:42n);
    assert.equal(first(n),n<0n?0n:n>=10n&&n<=99n?7n:42n);
    results+=2;
  }
  assert.equal(results,1020);
  for(const [invalid,code] of [
    [fixture.replace('regex! digits','regex!digits'),/E_BANG_KEYWORD_WHITESPACE/],
    [fixture.replace('regex! digits','regex ! digits'),/E_PATTERN_INDEX|E_REGEX_SYNTAX/],
    [fixture.replace('regex! digits','regex! p'),/E_REGEX_OPERAND/],
    [fixture.replace('ps[2]','ps[3]'),/E_PATTERN_INDEX/],
    [fixture.replace('ps[2]','ps[1]'),/E_REGEX_DOMAIN/],
    [fixture.replace('ps[2]','ps[0]'),/E_REGEX_DOMAIN/],
    [fixture.replace('match<int> s','match<int> n'),/E_REGEX_SYNTAX/],
    [fixture.replace('int n','int digits'),/E_REGEX_NAME/],
    [ordered.replace('first s','s'),/E_REGEX_OVERLAP/],
    [ordered.replace('p -> 7,\n    ps[2] -> 42','ps[2] -> 42,\n    p -> 7'),/E_REGEX_UNREACHABLE/],
    [guest('a','a').replace(', _ -> 0',''),/E_REGEX_COVERAGE/],
    [guest('(?=a)','a'),/E_REGEX_UNSUPPORTED/],
    [guest('(a)\\1','aa'),/E_REGEX_UNSUPPORTED/],
    ...['a**','a+++','a???','a{1}*','a}'].map(p=>[guest(p,'a'),/E_REGEX_SYNTAX/]),
    [guest('[z-a]','x'),/E_REGEX_SYNTAX/],
    [guest('[ab]*a[ab]{10}','a'),/E_REGEX_(PROOF_)?BUDGET/],
    [guest('(?:a{128}){128}','x'),/E_REGEX_BUDGET/],
    [fixture+' return 0;',/E_REGEX_SYNTAX/]
  ])compile(invalid,code);
  // A changed pattern must change runtime classification, including the
  // unsigned magnitude of i64::MIN. Check actual digits, not just the sign.
  const exact=compile(fixture.replace('[0-9]+','10203').replace('-[0-9]+','-9223372036854775808'));
  assert.equal(exact(10203n),42n);
  assert.equal(exact(10204n),0n);
  assert.equal(exact(-(1n<<63n)),7n);
  assert.equal(exact(-(1n<<63n)+1n),0n);
  const isolated=compile(fixture.replace('[0-9]+','1*').replace('-[0-9]+','2'));
  assert.equal(isolated(12n),0n);
  assert.equal(isolated(11n),42n);
  assert.equal(isolated(2n),7n);
  assert.equal(compile(guest('1*|2','12'))(),0n);
  assert.equal(compile(guest('(?:1*|2)3','123'))(),0n);
  const projected=fixture.replace('define pub fnc',
    'define fnc pick_pattern(Pattern left, Pattern right): Pattern { return right; }\n'+
    'define fnc keep_pattern(Pattern item): Pattern { return item; }\ndefine pub fnc')
    .replace('ps[2] ->','pick_pattern(ps[1], keep_pattern(ps[2])) ->')
    .replace('p ->','keep_pattern(p) ->');
  const badCalls=[
    projected.replace('ps[1]', 'ps[3]'),
    projected.replace('ps[1]', 'regex! missing'),
    projected.replace('ps[1], ', ''),
    projected.replace('keep_pattern(p)', 'keep_pattern(p, p)'),
    projected.replace('return right;', 'return missing;'),
    projected.replace('Pattern left', 'Pattern right'),
    projected.replace('return right;', 'return left;'),
    projected.replace('keep_pattern(p)', 'keep_pattern('.repeat(34)+'p'+')'.repeat(34)),
    projected.replace('keep_pattern(p)', 'keep_pattern(ps[2])')
  ];
  const projection=compile(projected);
  for(const n of [-1n,0n,42n])assert.equal(projection(n),n<0n?7n:42n);
  for(const source of badCalls)compile(source,/E_(REGEX|PATTERN)_/);
  // One compiled module per pattern. Each call receives a distinct i64.
  let differential=0;
  for(const pattern of ['1*|2','(1*|2)3','(1|2)*3','(1?)*2','(1|12)+','1{1,3}2?',
    '1{0,2}2*','[1-3]+','[^1-3]+','-?[0-9]{1,2}','(?:|0)1+','(0|1|2)*','(12|21){1,2}']){
    const run=compile(fixture.replace('[0-9]+',()=>pattern).replace('p -> 7,',''));
    const oracle=new RegExp('^(?:'+pattern+')$','u');
    for(let n=-2500n;n<=2500n;n++){
      assert.equal(run(n),oracle.test(String(n))?42n:0n,pattern+' '+n);
      differential++;
    }
  }
  assert.equal(differential,65013);
  console.log({results,rejected,additional:9,differential});
}finally{rmSync(tmp,{recursive:true,force:true});}
