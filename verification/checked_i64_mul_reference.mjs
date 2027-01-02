// Executable host references, not Atto compiler or guest qualification.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const C = String.raw`
typedef unsigned long long U;
typedef long long I;
_Static_assert(sizeof(U) == 8 && sizeof(I) == 8, "64-bit ABI required");
static U magnitude(I x) { return x < 0 ? 0ULL - (U)x : (U)x; }
int overflow(I a, I b) {
    U x = magnitude(a), y = magnitude(b);
    U limit = ((a < 0) != (b < 0)) ? (1ULL << 63) : ((1ULL << 63) - 1);
    return y != 0 && x > limit / y;
}
U product_bits(I a, I b) { return (U)a * (U)b; }
#ifdef NATIVE
#include <stdio.h>
int main(void) {
    I a, b;
    int n;
    while ((n = scanf("%lld %lld", &a, &b)) == 2) {
        if (overflow(a, b)) puts("overflow");
        else printf("%llu\n", product_bits(a, b));
    }
    return n == EOF && !ferror(stdin) && !ferror(stdout) ? 0 : 2;
}
#endif
`;
const JAVA = String.raw`
import java.io.*;
import java.math.BigInteger;
class MulReference {
    public static void main(String[] args) throws IOException {
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
        PrintWriter out = new PrintWriter(System.out);
        for (String line; (line = in.readLine()) != null;) {
            String[] v = line.split(" ");
            BigInteger p = new BigInteger(v[0]).multiply(new BigInteger(v[1]));
            try { out.println(Long.toUnsignedString(p.longValueExact())); }
            catch (ArithmeticException e) { out.println("overflow"); }
        }
        out.flush();
        if (out.checkError()) throw new IOException("output failure");
    }
}
`;
const LO = -(1n << 63n), HI = (1n << 63n)-1n, MASK = (1n << 64n)-1n;
let state = 271828n;
function next() {
  state = (state + 0x9e3779b97f4a7c15n) & MASK;
  let z = state;
  z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & MASK;
  z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & MASK;
  return z ^ (z >> 31n);
}
const full = () => BigInt.asIntN(64,next());
const near = () => (next()%2n ? 1n : -1n)*(3037000500n + next()%201n - 100n);
const edges = [LO,LO+1n,-(1n<<62n),-3037000501n,-3037000500n,-3037000499n,
  -2n,-1n,0n,1n,2n,3037000499n,3037000500n,3037000501n,1n<<62n,HI-1n,HI];
const pairs = edges.flatMap(a => edges.map(b => [a,b]));
for (let i=0;i<10000;i++) pairs.push([full(),full()]);
for (let i=0;i<10000;i++) pairs.push([full(),next()%7n-3n]);
for (let i=0;i<10000;i++) pairs.push([near(),near()]);
assert.equal(pairs.length,30289);
const data = pairs.map(([a,b]) => a+' '+b+'\n').join('');
const expected = pairs.map(([a,b]) => {
  const p = a*b;
  return p<LO || p>HI ? 'overflow' : (p&MASK).toString();
});
function run(command,args,input) {
  const r = spawnSync(command,args,{input,encoding:'utf8',timeout:120000,maxBuffer:8*1024*1024});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  assert.equal(r.status,0,r.stderr);
  assert.equal(r.stderr,'');
  return r.stdout;
}
const d = mkdtempSync(join(tmpdir(),'atto-mul-'));
try {
  const c=join(d,'ref.c'), j=join(d,'MulReference.java'), native=join(d,'ref'), wasm=join(d,'ref.wasm');
  writeFileSync(c,C); writeFileSync(j,JAVA);
  const flags=['-std=c17','-Wall','-Wextra','-Werror','-O2'];
  run('clang',[...flags,'-DNATIVE','-fsanitize=undefined','-fno-sanitize-recover=all',c,'-o',native]);
  run('clang',[...flags,'--target=wasm32-unknown-unknown','-nostdlib','-Wl,--no-entry',
    '-Wl,--export=overflow','-Wl,--export=product_bits',c,'-o',wasm]);
  run('javac',['-d',d,j]);
  const nativeRows=run(native,[],data).trimEnd().split('\n');
  const javaRows=run('java',['-cp',d,'MulReference'],data).trimEnd().split('\n');
  const mod=await WebAssembly.compile(readFileSync(wasm));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const {overflow,product_bits}=(await WebAssembly.instantiate(mod)).exports;
  assert.equal(nativeRows.length,expected.length); assert.equal(javaRows.length,expected.length);
  let positive=0,negative=0,wrapping=0,rejected=0;
  for (let i=0;i<pairs.length;i++) {
    const [a,b]=pairs[i], want=expected[i], status=overflow(a,b);
    assert.ok(status===0||status===1);
    const got=status ? 'overflow' : BigInt.asUintN(64,product_bits(a,b)).toString();
    assert.equal(nativeRows[i],want,`native ${a} ${b}`);
    assert.equal(javaRows[i],want,`java ${a} ${b}`);
    assert.equal(got,want,`wasm ${a} ${b}`);
    const m=(a<0n?-a:a)*(b<0n?-b:b), bad=want==='overflow';
    positive+=Number((m>HI)!==bad); negative+=Number((m>-LO)!==bad);
    wrapping+=Number(bad); rejected+=Number(bad);
  }
  assert.ok(Math.min(positive,negative,wrapping)>0);
  console.log(`I64_MUL_REFERENCE_PASS cases=${pairs.length} comparisons=${3*pairs.length} overflow=${rejected} admitted=${pairs.length-rejected} mutants=${positive},${negative},${wrapping} seed=271828`);
} finally { rmSync(d,{recursive:true,force:true}); }
