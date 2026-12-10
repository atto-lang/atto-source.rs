#!/usr/bin/env python3
"""Independent constant writes and spill rematerialization; not Rust emitter output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

MASK=(1<<64)-1
G=0x1122334455667788
LOC=('%r8','%r9','0(%rsp)','8(%rsp)','16(%rsp)','24(%rsp)')
P=(-(1<<63),-(1<<32),-(1<<31)-1,-(1<<31),-1,0,1,(1<<31)-1,1<<31,(1<<32)-1,1<<32,0x123456789abcdef,(1<<63)-1)


def materialize(k,d,v,opt):
    dst=LOC[d]
    if opt:
        if d<2:return [f'movabsq ${v}, {dst}']
        if k==1:return [f'movb ${v}, {dst}']
        if -(1<<31)<=v<(1<<31):return [f'movq ${v}, {dst}']
    return [f'movabsq ${v}, %r11',f'{"movb %r11b" if k==1 and d>=2 else "movq %r11"}, {dst}']


def transfer(k,s,d,v,opt):
    if opt and (k==1 or -(1<<31)<=v<(1<<31)):
        return materialize(k,d,v,True)
    return [f'{"movzbq" if k==1 else "movq"} {LOC[s]}, %r11',f'{"movb %r11b" if k==1 else "movq %r11"}, {LOC[d]}']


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
    asm=[];cases=[];counts={'define':0,'copy':0,'mutant':0};before=after=detected=0
    for k in (1,8):
        for v in ((0,1) if k==1 else P):
            pairs=[('define',None,d) for d in range(6)]+[('copy',s,d) for s,d in I.permutations(range(2,6),2)]
            for op,s,d in pairs:
                for opt in (False,True):
                    ops=materialize(k,d,v,opt) if op=='define' else transfer(k,s,d,v,opt)
                    if opt:after+=len(ops)
                    else:before+=len(ops)
                    name=f'f{len(cases)}';asm+=emit(name,ops);cases.append((name,k,v,s,d,op))
                # Wrong sign-extension of a wide immediate, modeled by truncating before encoding.
                if k==8 and not -(1<<31)<=v<(1<<31):
                    wrong=C.c_int32(v).value
                    assert wrong!=v
                    name=f'f{len(cases)}';asm+=emit(name,materialize(k,d,wrong,True));cases.append((name,k,v,s,d,'mutant'))
    asm.append('.section .note.GNU-stack,"",@progbits')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,k,v,s,d,op in cases:
            state=[G*(i+1)&MASK for i in range(6)]
            if s is not None:state[s]=(state[s]&~255)|v if k==1 else v&MASK
            expected=state.copy();expected[d]=(state[d]&~255)|v if k==1 and d>=2 else v&MASK
            out=(C.c_uint64*8)(G,*state,MASK^G)
            f=getattr(lib,name);f.argtypes=[C.POINTER(C.c_uint64)];f.restype=None
            f(C.cast(C.byref(out,8),C.POINTER(C.c_uint64)))
            match=tuple(out)==(G,*expected,MASK^G);counts[op]+=1
            if op=='mutant':assert not match;detected+=1
            else:assert match,(name,k,v,s,d,op)
    print(json.dumps(dict(definition_calls=counts['define'],copy_calls=counts['copy'],mutants=detected,instructions_before=before,instructions_after=after),sort_keys=True))

if __name__=='__main__':run()
