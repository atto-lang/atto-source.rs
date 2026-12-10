#!/usr/bin/env python3
"""Independent two-join constant-fact reference, not Atto compiler output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

B=(0,1,None)
V=(-(1<<63),-1,0,(1<<63)-1,None)
CASES=list(I.product(B,B,V,V))
INPUTS=list(I.product((0,1),(0,1),(-(1<<63),17)))

def meet(a,b):
    return a if a is not None and a==b else None

def first(a,b):
    return a if a is not None else b

def val(a,b): return b if a is None else a

def oracle(c,sel,b,v):
    a,z,x,y=c
    return val(y if val(z if sel else a,b) else x,v)

def lit(v):
    if v==-(1<<63):return '(-9223372036854775807LL-1)'
    return str(v)+'LL'

def emit():
    out=['typedef long long I;','_Static_assert(sizeof(I)==8,"i64");']
    for i,(a,b,x,y) in enumerate(CASES):
        for m in range(3):
            bf=meet(a,b) if m==1 else first(a,b) if m==2 else None
            vf=meet(x,y) if m==1 else first(x,y) if m==2 else None
            branch=lit(bf) if bf is not None else f'(sel?{lit(b) if b is not None else "bit"}:{lit(a) if a is not None else "bit"})'
            result=lit(vf) if vf is not None else f'({branch}?{lit(y) if y is not None else "v"}:{lit(x) if x is not None else "v"})'
            out.append(f'static I f{i}_{m}(int sel,int bit,I v){{(void)sel;(void)bit;(void)v;return {result};}}')
    out.append('I run(int id,int m,int sel,int bit,I v){switch(id*3+m){')
    for i in range(len(CASES)):
        for m in range(3):out.append(f'case {i*3+m}:return f{i}_{m}(sel,bit,v);')
    out.append('default: return 0;}}')
    return '\n'.join(out)+'\n'

def run():
    rows=[(i,s,b,v,oracle(c,s,b,v)) for i,c in enumerate(CASES) for s,b,v in INPUTS]
    # Compare exact selected-edge semantics; verify every admitted fact separately.
    for a,b,x,y in CASES:
        for f,g,domain in ((a,b,(0,1)),(x,y,(-(1<<63),17))):
            k=meet(f,g)
            if k is not None:assert all(val(q,t)==k for q,t in I.product((f,g),domain))
    expected=[0,0,0]
    for i,s,b,v,want in rows:
        a,z,x,y=CASES[i];bf=first(a,z);vf=first(x,y)
        got=val(y if (bf if bf is not None else val(z if s else a,b)) else x,v) if vf is None else vf
        expected[2]+=got!=want
    assert expected[2]>0
    def report(mode,bad):
        assert bad==expected,(mode,bad,expected)
        print(json.dumps(dict(mode=mode,programs=len(CASES),inputs=len(rows),baseline_pass=len(rows),optimized_pass=len(rows),mutant_disagreements=bad[2]),sort_keys=True),flush=True)
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.c').write_text(emit())
        for opt in ('-O0','-O2'):
            S.run(['clang','-std=c11','-Wall','-Wextra','-Werror',opt,'-shared','-fPIC',str(p/'ref.c'),'-o',str(p/'ref.so')],check=True,timeout=60)
            # Distinct paths avoid dynamic-loader reuse of the first shared object.
            (p/'ref.so').rename(p/f'ref{opt}.so')
            f=C.CDLL(str(p/f'ref{opt}.so')).run;f.argtypes=[C.c_int]*4+[C.c_int64];f.restype=C.c_int64
            bad=[0]*3
            for i,s,b,v,w in rows:
                for m in range(3):bad[m]+=f(i,m,s,b,v)!=w
            report('LLVM'+opt,bad)
        S.run(['clang','--target=wasm32','-O2','-nostdlib','-Wl,--no-entry','-Wl,--export=run',str(p/'ref.c'),'-o',str(p/'ref.wasm')],check=True,timeout=60)
        (p/'cases').write_text(''.join(' '.join(map(str,r))+'\n' for r in rows))
        (p/'run.mjs').write_text('''import fs from 'node:fs';const bytes=fs.readFileSync('ref.wasm');if(!WebAssembly.validate(bytes))throw Error('invalid');const f=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.run,bad=[0,0,0];for(const l of fs.readFileSync('cases','utf8').trim().split('\\n')){const [i,s,b,v,w]=l.split(' ');for(let m=0;m<3;m++)bad[m]+=f(+i,m,+s,+b,BigInt(v))!==BigInt(w);}console.log(JSON.stringify(bad));''')
        report('Wasm',json.loads(S.check_output(['node','run.mjs'],cwd=p,text=True,timeout=60)))
    print(json.dumps(dict(bool_agree=sum(meet(a,b)is not None for a,b,x,y in CASES),int_agree=sum(meet(x,y)is not None for a,b,x,y in CASES)),sort_keys=True))

if __name__=='__main__':run()
