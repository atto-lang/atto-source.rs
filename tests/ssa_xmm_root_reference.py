#!/usr/bin/env python3
"""Independent x86-64 SSE2 root effects, not production Atto output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

MASK = (1 << 64) - 1
P = (0, 1, MASK, 1 << 63, 0x7ff8000000000001, 0x0123456789abcdef)
G = 0x1122334455667788


def run():
    # Every function snapshots all 16 XMM roots, plus two 64-bit memory cells.
    # Legacy MOVSD register forms preserve destination upper 64 bits;
    # legacy memory loads clear them; stores touch exactly eight bytes.
    asm, cases = [], []
    def emit(op, s, d, mutant=False):
        name = f'f{len(cases)}'
        cases.append((name, op, s, d, mutant))
        a = ['.text', f'.globl {name}', f'{name}:']
        a += [f'movdqu {16*i}(%rdi), %xmm{i}' for i in range(16)]
        if op == 'move':
            a += [f'{"movaps" if mutant else "movsd"} %xmm{s}, %xmm{d}']
        elif op == 'load':
            a += [f'{"movlps" if mutant else "movsd"} {256+8*s}(%rdi), %xmm{d}']
        else:
            a += [f'{"movss" if mutant else "movsd"} %xmm{s}, {256+8*d}(%rdi)']
        a += [f'movdqu %xmm{i}, {16*i}(%rdi)' for i in range(16)]
        asm.extend(a+['ret'])
    for s,d in I.product(range(16),repeat=2):
        emit('move',s,d); emit('move',s,d,True)
    for m,r in I.product(range(2),range(16)):
        emit('load',m,r); emit('load',m,r,True)
        emit('store',r,m); emit('store',r,m,True)
    asm.append('.section .note.GNU-stack,"",@progbits')
    baseline = mutants = 0; detected = dict(move=0,load=0,store=0); equivalent = detected.copy()
    with tempfile.TemporaryDirectory() as t:
        p=Path(t); (p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,op,s,d,mut in cases:
            f=getattr(lib,name); f.argtypes=[C.POINTER(C.c_uint64)]; f.restype=None
            for v in P:
                state=[(G*(i+1))&MASK for i in range(34)]
                state[2*s if op!='load' else 32+s]=v
                expected=state.copy()
                if op=='move': expected[2*d]=v
                elif op=='load': expected[2*d:2*d+2]=[v,0]
                else: expected[32+d]=v
                buf=(C.c_uint64*36)(G,*state,MASK^G)
                f(C.cast(C.byref(buf,8),C.POINTER(C.c_uint64)))
                match=tuple(buf)==(G,*expected,MASK^G)
                if mut:
                    mutants+=1; (equivalent if match else detected)[op]+=1
                else:
                    assert match,(op,s,d,v,tuple(buf),expected);baseline+=1
    assert baseline==1920 and mutants==1920
    assert detected['move']==1440 and detected['load']==192 and detected['store']>0
    print(json.dumps(dict(baseline=baseline,mutants=mutants,detected=detected,equivalent=equivalent),sort_keys=True))

if __name__=='__main__':run()
