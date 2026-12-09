#!/usr/bin/env python3
"""Independent typed copy lowering; no production compiler execution claim."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

MASK=(1<<64)-1
G=0x1122334455667788
LOC=('%r8','%r9','0(%rsp)','8(%rsp)','16(%rsp)','24(%rsp)')
LOW={'%r8':'%r8b','%r9':'%r9b','%r11':'%r11b'}
P=(0,1,MASK,1<<63,0x7ff8000000000001,0x0123456789abcdef,0x8000000000000001,0x7fffffffffffffff)


def copy(k,s,d,mode):
    a,b=LOC[s],LOC[d]
    load=lambda x: f'movzbq {x}, %r11' if k==1 and '(' in x else f'movq {x}, %r11'
    store=lambda x: f'movb %r11b, {x}' if k==1 and '(' in x else f'movq %r11, {x}'
    if mode=='drop':return []
    if mode=='base':return [load(a),store(b)]
    if s==d:return []
    if s<2 and d<2:return [f'movq {a}, {b}']
    if s<2:return [f'movb {LOW[a]}, {b}' if k==1 else f'movq {a}, {b}']
    if d<2:return [f'movzbq {a}, {b}' if k==1 else f'movq {a}, {b}']
    return [load(a),store(b)]


def emit(name,ops):
    a=['.text',f'.globl {name}',f'{name}:','subq $32, %rsp']
    for i,p in enumerate(LOC):
        q=f'{8*i}(%rdi)'
        a.extend([f'movq {q}, %r11',f'movq %r11, {p}'] if i>=2 else [f'movq {q}, {p}'])
    a.extend(ops)
    for i,p in enumerate(LOC):
        q=f'{8*i}(%rdi)'
        a.extend([f'movq {p}, %r11',f'movq %r11, {q}'] if i>=2 else [f'movq {p}, {q}'])
    return a+['addq $32, %rsp','ret']


def run():
    asm=[];cases=[];counts={'base':0,'opt':0,'drop':0};detected=equivalent=0;before=after=0
    for k,s,d in I.product((1,8),range(6),range(6)):
        for mode in counts:
            if mode=='drop' and s==d:continue
            ops=copy(k,s,d,mode);name=f'f{len(cases)}';asm+=emit(name,ops);cases.append((name,k,s,d,mode))
            if mode=='base':before+=len(ops)
            elif mode=='opt':after+=len(ops)
    asm.append('.section .note.GNU-stack,"",@progbits')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,k,s,d,mode in cases:
            f=getattr(lib,name);f.argtypes=[C.POINTER(C.c_uint64)];f.restype=None
            for v in ((0,1) if k==1 else P):
                state=[G*(i+1)&MASK for i in range(6)]
                state[s]=(state[s]&~255)|v if k==1 and s>=2 else v
                expected=state.copy();expected[d]=(state[d]&~255)|v if k==1 and d>=2 else v
                out=(C.c_uint64*8)(G,*state,MASK^G)
                f(C.cast(C.byref(out,8),C.POINTER(C.c_uint64)))
                match=tuple(out)==(G,*expected,MASK^G);counts[mode]+=1
                if mode=='drop':detected+=not match;equivalent+=match
                else:assert match,(k,s,d,mode,v,tuple(out),expected)
    assert counts['base']==counts['opt']==360 and detected>0
    print(json.dumps(dict(pair_configurations=72,baseline_calls=counts['base'],optimized_calls=counts['opt'],mutant_calls=counts['drop'],mutants_detected=detected,mutants_equivalent=equivalent,copy_instructions_before=before,copy_instructions_after=after),sort_keys=True))

if __name__=='__main__':run()
