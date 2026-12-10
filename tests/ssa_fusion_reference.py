#!/usr/bin/env python3
"""Independent CFG fusion reference; not Atto compiler output."""
from itertools import product, combinations
from pathlib import Path
import ctypes as C
import json, subprocess as S, tempfile

N=5

def graphs():
    options=[ [()]+[(j,) for j in range(i+1,N)]+list(combinations(range(i+1,N),2)) for i in range(N)]
    for g in product(*options):
        live={0}
        for i in range(N):
            if i in live:live.update(g[i])
        if len(live)==N:yield g

def fuse(g):
    n=len(g)
    preds=[sum(i in s for s in g) for i in range(n)]
    owner=list(range(n))
    for i,s in enumerate(g):
        if len(s)==1 and preds[s[0]]==1:owner[s[0]]=owner[i]
    groups=[tuple(i for i in range(n) if owner[i]==r) for r in range(n) if owner[r]==r]
    mapping={v:j for j,group in enumerate(groups) for v in group}
    successors=[tuple(mapping[t] for t in g[group[-1]]) for group in groups]
    assert all(t>i for i,s in enumerate(successors) for t in s)
    assert sorted(v for group in groups for v in group)==list(range(n))
    # An original phi at a group head must keep precisely its incoming edges.
    for i,group in enumerate(groups):
        original={mapping[p] for p,s in enumerate(g) if group[0] in s}
        actual={p for p,s in enumerate(successors) if i in s}
        assert original==actual
    return groups,successors

def walk(g,bits):
    i=0;trace=[]
    while True:
        trace.append(i);s=g[i]
        if not s:return trace
        i=s[(bits>>i)&1] if len(s)==2 else s[0]

def walk_fused(groups,succ,bits):
    i=0;trace=[]
    while True:
        trace.extend(groups[i]);s=succ[i]
        if not s:return trace
        i=s[(bits>>groups[i][-1])&1] if len(s)==2 else s[0]

def encode(trace):
    x=0
    for v in trace:x=x*8+v+1
    return x

def emit(name,groups,succ):
    out=[f'static int {name}(int bits){{int x=0;(void)bits;goto b0;']
    for i,group in enumerate(groups):
        out.append(f'b{i}:;')
        for v in group:out.append(f'x=x*8+{v+1};')
        s=succ[i]
        if not s:out.append('return x;')
        elif len(s)==1:out.append(f'goto b{s[0]};')
        else:out.append(f'if((bits>>{group[-1]})&1)goto b{s[1]};else goto b{s[0]};')
    return ''.join(out)+'}'

def run():
    gs=list(graphs());rows=[];code=[];removed=changed=unsafe=0
    for j,g in enumerate(gs):
        groups,succ=fuse(g);removed+=N-len(groups);changed+=len(groups)<N
        second,again=fuse(succ)
        assert second==[(i,) for i in range(len(groups))] and again==succ
        # Negative control: collapsing a target with multiple incoming edges.
        unsafe+=sum(len(s)==1 and sum(s[0] in z for z in g)>1 for s in g)
        code.append(emit(f'f{j}_0',[(i,) for i in range(N)],g));code.append(emit(f'f{j}_1',groups,succ))
        for bits in range(1<<N):
            expected=walk(g,bits);assert walk_fused(groups,succ,bits)==expected
            rows.append((j,bits,encode(expected)))
    code.append('int run(int id,int mode,int bits){switch(id*2+mode){')
    for j in range(len(gs)):
        for m in range(2):code.append(f'case {j*2+m}:return f{j}_{m}(bits);')
    code.append('default:return -1;}}')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.c').write_text('\n'.join(code)+'\n')
        for opt in ('-O0','-O2'):
            so=p/f'ref{opt}.so';S.run(['clang','-std=c11','-Wall','-Wextra','-Werror',opt,'-shared','-fPIC',str(p/'ref.c'),'-o',str(so)],check=True,timeout=60)
            f=C.CDLL(str(so)).run;f.argtypes=[C.c_int]*3;f.restype=C.c_int
            for j,b,w in rows:
                for m in (0,1):assert f(j,m,b)==w
            print(json.dumps(dict(mode='LLVM'+opt,baseline=len(rows),optimized=len(rows)),sort_keys=True))
        S.run(['clang','--target=wasm32','-O2','-nostdlib','-Wl,--no-entry','-Wl,--export=run',str(p/'ref.c'),'-o',str(p/'ref.wasm')],check=True,timeout=60)
        (p/'rows.json').write_text(json.dumps(rows))
        (p/'run.mjs').write_text("import fs from 'node:fs';const f=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync('ref.wasm'))).exports.run;const rows=JSON.parse(fs.readFileSync('rows.json'));for(const [j,b,w] of rows)for(let m=0;m<2;m++)if(f(j,m,b)!==w)throw Error('mismatch');console.log(rows.length);")
        n=int(S.check_output(['node','run.mjs'],cwd=p,text=True,timeout=60));assert n==len(rows)
        print(json.dumps(dict(mode='Wasm',baseline=n,optimized=n),sort_keys=True))
    print(json.dumps(dict(graphs=len(gs),changed_graphs=changed,removed_blocks=removed,unsafe_multi_pred_edges=unsafe),sort_keys=True))

if __name__=='__main__':run()
