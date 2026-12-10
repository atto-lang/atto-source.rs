#!/usr/bin/env python3
"""Independent native GPR view reference; not Atto compiler output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

ROOTS = [('rax','eax','ax','al'),('rcx','ecx','cx','cl'),('rdx','edx','dx','dl'),('rsi','esi','si','sil'),('r8','r8d','r8w','r8b'),('r9','r9d','r9w','r9b'),('r10','r10d','r10w','r10b'),('r11','r11d','r11w','r11b')]
MASK = (1<<64)-1
PAYLOADS = (0,1,MASK,1<<63,0x7ff8000000000001,0x0123456789abcdef)
G = 0x1122334455667788

def run():
    asm=[]; cases=[]
    def reg(i,w): return '%'+ROOTS[i][{64:0,32:1,16:2,8:3}[w]]
    def emit(op,s,d,w,mut):
        name=f'f{len(cases)}';cases.append((name,op,s,d,w,mut))
        a=['.text',f'.globl {name}',f'{name}:']
        a += [f'movq {8*i}(%rdi), {reg(i,64)}' for i in range(8)]
        if op=='move':
            width=({8:64,16:64,32:64,64:32}[w] if mut else w)
            a += [f'mov{ {8:"b",16:"w",32:"l",64:"q"}[width]} {reg(s,width)}, {reg(d,width)}']
        elif op=='load':
            a += [f'movb {64+8*s}(%rdi), {reg(d,8)}' if mut else f'movzbq {64+8*s}(%rdi), {reg(d,64)}']
        else:
            a += [f'movq {reg(s,64)}, {64+8*d}(%rdi)' if mut else f'movb {reg(s,8)}, {64+8*d}(%rdi)']
        a += [f'movq {reg(i,64)}, {8*i}(%rdi)' for i in range(8)]
        asm.extend(a+['ret'])
    for s,d,w,mut in I.product(range(8),range(8),(8,16,32,64),(False,True)):
        emit('move',s,d,w,mut)
    for m,r,mut in I.product(range(2),range(8),(False,True)):
        emit('load',m,r,8,mut);emit('store',r,m,8,mut)
    asm.append('.section .note.GNU-stack,"",@progbits')
    baseline=0; detected={}; equivalent={}
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,op,s,d,w,mut in cases:
            f=getattr(lib,name);f.argtypes=[C.POINTER(C.c_uint64)];f.restype=None
            for v in PAYLOADS:
                state=[(G*(i+1))&MASK for i in range(10)]
                state[s if op!='load' else 8+s]=v
                expected=state.copy(); mask=(1<<w)-1
                if op=='move': expected[d]=((state[d]&~mask) if w<32 else 0)|(v&mask)
                elif op=='load': expected[d]=v&255
                else: expected[8+d]=(state[8+d]&~255)|(v&255)
                out=(C.c_uint64*12)(G,*state,MASK^G)
                f(C.cast(C.byref(out,8),C.POINTER(C.c_uint64)))
                match=tuple(out)==(G,*expected,MASK^G)
                if mut:
                    key=op+str(w);dst=equivalent if match else detected;dst[key]=dst.get(key,0)+1
                else:
                    if not match:raise AssertionError((op,s,d,w,v,tuple(out),expected))
                    baseline+=1
    assert baseline==1728 and sum(detected.values())+sum(equivalent.values())==1728
    print(json.dumps(dict(baseline=baseline,detected=detected,equivalent=equivalent,functions=len(cases)),sort_keys=True))
if __name__=='__main__':run()
