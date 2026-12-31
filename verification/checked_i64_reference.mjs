// Independent host arithmetic references, not Atto compiler qualification.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, writeFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const C = String.raw`
#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
int main(void) {
  int op, n; int64_t a,b,r;
  while ((n=scanf("%d %" SCNd64 " %" SCNd64, &op,&a,&b))==3) {
    int bad;
    switch(op) {
      case 0: bad=__builtin_add_overflow(a,b,&r); break;
      case 1: bad=__builtin_sub_overflow(a,b,&r); break;
      case 2: bad=__builtin_mul_overflow(a,b,&r); break;
      case 3: bad=__builtin_sub_overflow((int64_t)0,a,&r); break;
      default: return 2;
    }
    if(bad) puts("overflow"); else printf("%" PRId64 "\n",r);
  }
  return n==EOF && !ferror(stdin) && !ferror(stdout) ? 0 : 2;
}
`;
const JAVA = String.raw`
import java.io.*;
public class Checked {
  public static void main(String[] args) throws IOException {
    BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
    PrintWriter out = new PrintWriter(System.out);
    for (String line; (line=in.readLine()) != null;) {
      String[] v=line.split(" ");
      if(v.length!=3) throw new IllegalArgumentException();
      int op=Integer.parseInt(v[0]); long a=Long.parseLong(v[1]),b=Long.parseLong(v[2]);
      try {
        long r=switch(op) {
          case 0 -> Math.addExact(a,b); case 1 -> Math.subtractExact(a,b);
          case 2 -> Math.multiplyExact(a,b); case 3 -> Math.negateExact(a);
          default -> throw new IllegalArgumentException();
        };
        out.println(r);
      } catch(ArithmeticException e) { out.println("overflow"); }
    }
    out.flush(); if(out.checkError()) throw new IOException("output failure");
  }
}
`;
const MIN=-(1n<<63n), MAX=(1n<<63n)-1n, MASK=(1n<<64n)-1n;
let seed=0xa770n;
function next() {
  seed=(seed+0x9e3779b97f4a7c15n)&MASK;
  let z=seed;
  z=((z^(z>>30n))*0xbf58476d1ce4e5b9n)&MASK;
  z=((z^(z>>27n))*0x94d049bb133111ebn)&MASK;
  return BigInt.asIntN(64,z^(z>>31n));
}
const values=[MIN,MIN+1n,MIN+2n,-(1n<<62n),-3037000500n,-3037000499n,-(1n<<32n),-(1n<<31n),-2n,-1n,0n,1n,2n,(1n<<31n)-1n,1n<<31n,1n<<32n,3037000499n,3037000500n,1n<<62n,MAX-2n,MAX-1n,MAX];
const cases=[];
for(let op=0;op<4;op++) for(const a of values) for(const b of values) cases.push([op,a,b]);
for(let op=0;op<4;op++) for(let i=0;i<2048;i++) cases.push([op,next(),next()]);
assert.equal(cases.length,10128);
const data=cases.map(c=>c.join(' ')+'\n').join('');
const exact=([op,a,b])=>[a+b,a-b,a*b,-a][op];
const expected=cases.map(c=>{const x=exact(c);return x<MIN||x>MAX?'overflow':String(x);});
function run(command,args,input) {
  const r=spawnSync(command,args,{input,encoding:'utf8',timeout:60000,maxBuffer:8*1024*1024});
  assert.ifError(r.error); assert.equal(r.signal,null); assert.equal(r.status,0,r.stderr);
  assert.equal(r.stderr,''); return r.stdout;
}
const d=mkdtempSync(join(tmpdir(),'atto-i64-all-'));
try {
  const c=join(d,'checked.c'), j=join(d,'Checked.java'), exe=join(d,'checked');
  writeFileSync(c,C);writeFileSync(j,JAVA);
  run('clang',['-std=c17','-Wall','-Wextra','-Werror','-fsanitize=undefined','-fno-sanitize-recover=all',c,'-o',exe]);
  run('javac',['-Xlint:all','-Werror','-d',d,j]);
  for(const [label,rows] of [['clang',run(exe,[],data)],['java',run('java',['-cp',d,'Checked'],data)]]) {
    const actual=rows.trimEnd().split('\n');assert.equal(actual.length,expected.length);
    for(let i=0;i<actual.length;i++) assert.equal(actual[i],expected[i],label+' '+cases[i].join(' '));
  }
  // Independently classify with signed-width roundtrip (not the range oracle).
  let overflow=0;
  for(let i=0;i<cases.length;i++) {
    const x=exact(cases[i]), narrow=BigInt.asIntN(64,x), got=x===narrow?String(narrow):'overflow';
    assert.equal(got,expected[i]);overflow+=Number(got==='overflow');
  }
  assert.ok(overflow>0);assert.equal(expected[cases.findIndex(([o,a,b])=>o===0&&a===MAX&&b===1n)],'overflow');
  assert.equal(expected[cases.findIndex(([o,a])=>o===3&&a===MIN)],'overflow');
  console.log('I64_REFERENCE_PASS cases='+cases.length+' comparisons='+3*cases.length+' overflow='+overflow+' seed=42864');
} finally {rmSync(d,{recursive:true,force:true});}
