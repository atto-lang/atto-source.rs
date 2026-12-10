#!/usr/bin/env python3
"""Independent typed SSA copy/phi simplification; generated LLVM IR, not Atto output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

CASES=list(I.product((0,1),repeat=5))
PAYLOADS=((0,1),(-1,17),(-(1<<63),(1<<63)-1),(42,42))


def graph(c):
    a,b,d,e,r=c
    # two copies per arm; two phis; copy of selected phi; one-edge phi; final copy
    return [[('copy',2,(a,)),('copy',3,(2,)),('copy',4,(d,))],
            [('copy',5,(b,)),('copy',6,(5,)),('copy',7,(e,))],
            [('phi',8,(3,6)),('phi',9,(4,7)),('copy',10,(8+r,))],
            [('phi',11,(10,)),('copy',12,(11,))]]


def simplify(g,mutant=False):
    alias={0:0,1:1};out=[]
    for block in g:
        kept=[]
        for op,d,src in block:
            args=tuple(alias[s] for s in src)
            if op=='copy' or len(set(args))==1 or mutant:
                alias[d]=args[0]
            else:
                alias[d]=d;kept.append((op,d,args))
        out.append(kept)
    # Only the return's dependencies survive; roots are parameters or retained phis.
    live={alias[12]}
    for block in reversed(out):
        for op,d,src in reversed(block):
            if d in live:live.update(src)
    return [[d for d in block if d[1] in live] for block in out],alias[12]


def interpret(g,flag,a,b):
    values={0:a,1:b}
    for i in (0 if flag else 1,2,3):
        for op,d,src in g[i]:
            values[d]=values[src[0 if op=='copy' or i==3 or flag else 1]]
    return values[12]


def emit(name,g,root):
    val=lambda i:('%a','%b')[i] if i<2 else f'%v{i}'
    out=[f'define i64 @{name}(i32 %flag, i64 %a, i64 %b) {{','entry:','  %cond = icmp ne i32 %flag, 0','  br i1 %cond, label %left, label %right']
    for i,(label,block) in enumerate(zip(('left','right','join','tail'),g)):
        out.append(label+':')
        for op,d,src in block:
            if op=='copy':out.append(f'  %v{d} = add i64 {val(src[0])}, 0')
            elif i==2:out.append(f'  %v{d} = phi i64 [ {val(src[0])}, %left ], [ {val(src[1])}, %right ]')
            elif i==3:out.append(f'  %v{d} = phi i64 [ {val(src[0])}, %join ]')
            else:raise AssertionError('phi block')
        out.append('  br label %join' if i<2 else '  br label %tail' if i==2 else f'  ret i64 {val(root)}')
    return '\n'.join(out+['}'])


def run():
    rows=[];lines=[];before=after=phis_before=phis_after=0;expected_bad=0
    for i,c in enumerate(CASES):
        g=graph(c);opt,root=simplify(g);bad,badroot=simplify(g,True)
        before+=sum(map(len,g));after+=sum(map(len,opt))
        phis_before+=sum(op=='phi' for block in g for op,_,_ in block)
        phis_after+=sum(op=='phi' for block in opt for op,_,_ in block)
        assert all(op=='phi' and len(set(src))>1 for block in opt for op,_,src in block)
        assert badroot in (0,1) and not any(bad)
        for flag,(a,b) in I.product((0,1),PAYLOADS):
            w=interpret(g,flag,a,b);rows.append((i,flag,a,b,w));expected_bad+=(a,b)[badroot]!=w
        for m,(body,r) in enumerate(((g,12),(opt,root),(bad,badroot))):lines.append(emit(f'f{i}_{m}',body,r))
    lines+=['define i64 @run(i32 %id, i32 %mode, i32 %flag, i64 %a, i64 %b) {','entry:','  %mul = mul i32 %id, 3','  %index = add i32 %mul, %mode','  switch i32 %index, label %bad [']
    for i in range(len(CASES)):
        for m in range(3):lines.append(f'    i32 {3*i+m}, label %case{i}_{m}')
    lines+= [']','bad:','  ret i64 0']
    for i in range(len(CASES)):
        for m in range(3):lines += [f'case{i}_{m}:',f'  %r{i}_{m} = call i64 @f{i}_{m}(i32 %flag, i64 %a, i64 %b)',f'  ret i64 %r{i}_{m}']
    lines.append('}')
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp);(p/'ref.ll').write_text('\n'.join(lines)+'\n');(p/'cases').write_text(''.join(' '.join(map(str,r))+'\n' for r in rows))
        def report(mode,bad):
            assert bad==[0,0,expected_bad],(mode,bad,expected_bad)
            print(json.dumps(dict(mode=mode,baseline=len(rows),optimized=len(rows),mutant_disagreements=bad[2]),sort_keys=True),flush=True)
        for opt in ('-O0','-O2'):
            so=p/f'ref{opt}.so';S.run(['clang','-Wno-override-module',opt,'-shared','-fPIC',str(p/'ref.ll'),'-o',str(so)],check=True,timeout=60)
            f=C.CDLL(str(so)).run;f.argtypes=[C.c_int]*3+[C.c_int64]*2;f.restype=C.c_int64
            bad=[0,0,0]
            for i,flag,a,b,w in rows:
                for m in range(3):bad[m]+=f(i,m,flag,a,b)!=w
            report('LLVM'+opt,bad)
        S.run(['clang','--target=wasm32','-Wno-override-module','-O2','-nostdlib','-Wl,--no-entry','-Wl,--export=run',str(p/'ref.ll'),'-o',str(p/'ref.wasm')],check=True,timeout=60)
        (p/'run.mjs').write_text('''import fs from 'node:fs';const bytes=fs.readFileSync('ref.wasm');if(!WebAssembly.validate(bytes))throw Error('invalid');const f=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.run,bad=[0,0,0];for(const l of fs.readFileSync('cases','utf8').trim().split('\\n')){const [i,flag,a,b,w]=l.split(' ');for(let m=0;m<3;m++)bad[m]+=f(+i,m,+flag,BigInt(a),BigInt(b))!==BigInt(w);}console.log(JSON.stringify(bad));''')
        report('Wasm',json.loads(S.check_output(['node','run.mjs'],cwd=p,text=True,timeout=60)))
    print(json.dumps(dict(configurations=len(CASES),definitions_before=before,definitions_after=after,phis_before=phis_before,phis_after=phis_after),sort_keys=True))

if __name__=='__main__':run()
