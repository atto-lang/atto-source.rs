#!/usr/bin/env python3
"""Independent forward CFG edge pruning reference; not Rust output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

D=(0,1,None)
CASES=list(I.product(D,repeat=4))
INPUTS=list(I.product((0,1),repeat=4))

def val(f,i):return i if f is None else f

def oracle(f,x):
    c0,c1,a,b=map(lambda pair:val(*pair),zip(f,x))
    pred=1 if c0 and c1 else 2
    return 11 if (a if pred==1 else b) else -17

def plan(f):
    c0,c1,a,b=f
    edges={(0,t) for t in ((1,2) if c0 is None else (1 if c0 else 2,))}
    if (0,1) in edges:
        edges.update((1,t) for t in ((3,2) if c1 is None else (3 if c1 else 2,)))
    if (0,2) in edges or (1,2) in edges:edges.add((2,3))
    incoming={p:v for p,v in ((1,a),(2,b)) if (p,3) in edges}
    assert incoming
    values=list(incoming.values())
    known=values[0] if values[0] is not None and all(v==values[0] for v in values) else None
    edges.update((3,t) for t in ((4,5) if known is None else (4 if known else 5,)))
    live={0}|{t for p,t in edges}
    return edges,live,incoming,known

def emit(f,opt):
    edges,live,incoming,known=plan(f) if opt else ({(0,1),(0,2),(1,2),(1,3),(2,3),(3,4),(3,5)},set(range(6)),{1:f[2],2:f[3]},None)
    expr=lambda v,i: str(v) if v is not None else 'x'+str(i)
    out=['int p=0;(void)p;(void)x0;(void)x1;(void)x2;(void)x3;goto b0;']
    def go(src,dst):
        if src in incoming and dst==3:return f'p={expr(incoming[src],src+1)};goto b3;'
        return f'goto b{dst};'
    for b in sorted(live):
        out.append(f'b{b}:;')
        if b>=4:out.append('return '+('11' if b==4 else '-17')+';');continue
        targets=sorted(t for s,t in edges if s==b)
        if len(targets)==1:out.append(go(b,targets[0]));continue
        yes,no={0:(1,2),1:(3,2),3:(4,5)}[b]
        cond=expr(f[b],b) if b<2 else 'p'
        out.append(f'if({cond}){{{go(b,yes)}}}else{{{go(b,no)}}}')
    return ''.join(out)

def run():
    blocks=edges_removed=phis_removed=bad_filter=bad_first=0
    rows=[];src=[]
    for i,f in enumerate(CASES):
        edges,live,incoming,known=plan(f)
        blocks+=6-len(live);edges_removed+=7-len(edges);phis_removed+=2-len(incoming)
        bad_filter+=set(incoming)!={p for p in (1,2) if p in live}
        for x in INPUTS:
            want=oracle(f,x);rows.append((i,*x,want))
            # Independently collect actual path and confirm every traversed edge survives.
            c0,c1,a,b=[val(q,z) for q,z in zip(f,x)]
            path=[0,1,3] if c0 and c1 else [0,1,2,3] if c0 else [0,2,3]
            path.append(4 if (a if path[-2]==1 else b) else 5)
            assert all(e in edges for e in zip(path,path[1:]))
            assert path[-2]==3 and path[-3] in incoming
            if known is not None:assert known==(a if path[-3]==1 else b)
            first=next((v for v in incoming.values() if v is not None),None)
            if first is not None:bad_first+=(11 if first else -17)!=want
        for m in (0,1):src.append(f'static int f{i}_{m}(int x0,int x1,int x2,int x3){{{emit(f,m)}}}')
    src.append('int run(int id,int m,int a,int b,int c,int d){switch(id*2+m){')
    for i in range(len(CASES)):
        for m in (0,1):src.append(f'case {2*i+m}:return f{i}_{m}(a,b,c,d);')
    src.append('default:return 0;}}')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.c').write_text('\n'.join(src)+'\n');(p/'cases').write_text(''.join(' '.join(map(str,r))+'\n' for r in rows))
        for opt in ('-O0','-O2'):
            so=p/f'ref{opt}.so';S.run(['clang','-std=c11','-Wall','-Wextra','-Werror',opt,'-shared','-fPIC',str(p/'ref.c'),'-o',str(so)],check=True,timeout=60)
            f=C.CDLL(str(so)).run;f.argtypes=[C.c_int]*6;f.restype=C.c_int
            for i,a,b,c,d,w in rows:
                for m in (0,1):assert f(i,m,a,b,c,d)==w
            print(json.dumps(dict(mode='LLVM'+opt,baseline=len(rows),optimized=len(rows)),sort_keys=True))
        S.run(['clang','--target=wasm32','-O2','-nostdlib','-Wl,--no-entry','-Wl,--export=run',str(p/'ref.c'),'-o',str(p/'ref.wasm')],check=True,timeout=60)
        (p/'run.mjs').write_text('''import fs from 'node:fs';const f=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('ref.wasm'))).exports.run;let n=0;for(const l of fs.readFileSync('cases','utf8').trim().split('\\n')){const [i,a,b,c,d,w]=l.split(' ').map(Number);for(let m=0;m<2;m++)if(f(i,m,a,b,c,d)!==w)throw Error('mismatch');n++;}console.log(n);''')
        n=int(S.check_output(['node','run.mjs'],cwd=p,text=True,timeout=60));assert n==len(rows)
        print(json.dumps(dict(mode='Wasm',baseline=n,optimized=n),sort_keys=True))
    assert bad_filter>0 and bad_first>0
    print(json.dumps(dict(configurations=len(CASES),removed_blocks=blocks,removed_edges=edges_removed,removed_phi_inputs=phis_removed,predecessor_only_mutants=bad_filter,first_known_disagreements=bad_first),sort_keys=True))

if __name__=='__main__':run()
