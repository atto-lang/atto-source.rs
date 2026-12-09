#!/usr/bin/env python3
"""Independent pure SSA dependency elimination; generated LLVM IR, not Atto output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

CASES=list(I.product((0,1),repeat=6))
# Four possible returned definitions for each graph.
CASES=[(*c,r) for c in CASES for r in (7,8,9,10)]
DEFS=set(range(3,11))
PARAMS={0,1,2}
PAYLOADS=((0,1),(-1,17),(-(1<<63),(1<<63)-1))

def graph(c):
    l,r,p,q,u,v,root=c
    return {3:(l,),4:(1-l,),5:(r,),6:(1-r,),7:(3+p,5+q),8:(4-p,6-q),9:(7+u,),10:(7+v,)},root

def mark(deps,root):
    work=[root];seen=set()
    while work:
        d=work.pop()
        if d in seen or d in PARAMS:continue
        seen.add(d);work.extend(deps[d])
    return seen

def closed(deps,root,keep):
    return root in keep and all(set(deps[d])<=keep|PARAMS for d in keep)

def interpret(deps,root,flag,a,b):
    values={0:a,1:b,2:flag}
    for d in ((3,4) if flag else (5,6)):
        values[d]=values[deps[d][0]]
    for d in (7,8):values[d]=values[deps[d][0 if flag else 1]]
    for d in (9,10):values[d]=values[deps[d][0]]
    return values[root]

def emit(name,deps,root,keep):
    def val(i):return '%'+('a','b','flag')[i] if i in PARAMS else f'%v{i}'
    out=[f'define i64 @{name}(i32 %flag, i64 %a, i64 %b) {{','entry:','  %cond = icmp ne i32 %flag, 0','  br i1 %cond, label %left, label %right']
    for label,ids in [('left',(3,4)),('right',(5,6))]:
        out.append(label+':')
        for d in ids:
            if d in keep:out.append(f'  %v{d} = add i64 {val(deps[d][0])}, 0')
        out.append('  br label %join')
    out.append('join:')
    for d in (7,8):
        if d in keep:out.append(f'  %v{d} = phi i64 [ {val(deps[d][0])}, %left ], [ {val(deps[d][1])}, %right ]')
    for d in (9,10):
        if d in keep:out.append(f'  %v{d} = add i64 {val(deps[d][0])}, 0')
    return '\n'.join(out+[f'  ret i64 {val(root)}','}'])

def run():
    lines=[];rows=[];removed=removed_phi=bad=checked=0
    for i,c in enumerate(CASES):
        deps,root=graph(c);keep=mark(deps,root)
        assert closed(deps,root,keep)
        # Independent exhaustive subset minimality: every valid closed set contains keep.
        for mask in range(256):
            trial={d for d in DEFS if mask&(1<<(d-3))}
            checked+=1
            if closed(deps,root,trial):assert keep<=trial
        for d in keep:
            assert not closed(deps,root,keep-{d});bad+=1
        removed+=len(DEFS-keep);removed_phi+=len({7,8}-keep)
        for m,slots in enumerate((DEFS,keep)):lines.append(emit(f'f{i}_{m}',deps,root,slots))
        for flag,(a,b) in I.product((0,1),PAYLOADS):rows.append((i,flag,a,b,interpret(deps,root,flag,a,b)))
    lines+=['define i64 @run(i32 %id, i32 %mode, i32 %flag, i64 %a, i64 %b) {','entry:','  %mul = mul i32 %id, 2','  %index = add i32 %mul, %mode','  switch i32 %index, label %bad [']
    for i in range(len(CASES)):
        for m in (0,1):lines.append(f'    i32 {2*i+m}, label %case{i}_{m}')
    lines+= [']','bad:','  ret i64 0']
    for i in range(len(CASES)):
        for m in (0,1):lines += [f'case{i}_{m}:',f'  %r{i}_{m} = call i64 @f{i}_{m}(i32 %flag, i64 %a, i64 %b)',f'  ret i64 %r{i}_{m}']
    lines.append('}')
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp);(p/'ref.ll').write_text('\n'.join(lines)+'\n');(p/'cases').write_text(''.join(' '.join(map(str,r))+'\n' for r in rows))
        for opt in ('-O0','-O2'):
            so=p/f'ref{opt}.so';S.run(['clang','-Wno-override-module',opt,'-shared','-fPIC',str(p/'ref.ll'),'-o',str(so)],check=True,timeout=60)
            f=C.CDLL(str(so)).run;f.argtypes=[C.c_int]*3+[C.c_int64]*2;f.restype=C.c_int64
            for i,flag,a,b,w in rows:
                for m in (0,1):assert f(i,m,flag,a,b)==w
            print(json.dumps(dict(mode='LLVM'+opt,baseline=len(rows),optimized=len(rows)),sort_keys=True),flush=True)
        S.run(['clang','--target=wasm32','-Wno-override-module','-O2','-nostdlib','-Wl,--no-entry','-Wl,--export=run',str(p/'ref.ll'),'-o',str(p/'ref.wasm')],check=True,timeout=60)
        (p/'run.mjs').write_text('''import fs from 'node:fs';const bytes=fs.readFileSync('ref.wasm');if(!WebAssembly.validate(bytes))throw Error('invalid');const f=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.run;let n=0;for(const l of fs.readFileSync('cases','utf8').trim().split('\\n')){const [i,flag,a,b,w]=l.split(' ');for(let m=0;m<2;m++)if(f(+i,m,+flag,BigInt(a),BigInt(b))!==BigInt(w))throw Error('mismatch');n++;}console.log(n);''')
        n=int(S.check_output(['node','run.mjs'],cwd=p,text=True,timeout=60));assert n==len(rows)
        print(json.dumps(dict(mode='Wasm',baseline=n,optimized=n),sort_keys=True))
    print(json.dumps(dict(configurations=len(CASES),removed_definitions=removed,removed_phis=removed_phi,subsets_checked=checked,missing_dependency_rejected=bad),sort_keys=True))

if __name__=='__main__':run()
