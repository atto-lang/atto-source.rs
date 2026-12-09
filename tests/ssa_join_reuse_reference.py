#!/usr/bin/env python3
"""Independent selected-edge spill reuse reference; not Atto emitter output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

N=4
G=0x1122334455667788
MASK=(1<<64)-1
# SSA IDs 0,1,2 are incoming payloads; 3 is live through both edges.
# IDs 4,5 are simultaneous phi destinations. Two predecessor snapshots:
# false=(0,1), true=(1,2). All incoming values exist on both arms.
SOURCES=((0,1),(1,2))
POINTS=((0,1,2,3),(3,4,5))
PAYLOADS=((11,22,33,44),(0,MASK,1<<63,0x7ff8000000000001))

def valid(cells):
    return all(len({cells[i] for i in p})==len(p) for p in POINTS)

def schedule(bundle):
    pending={d:s for d,s in bundle.items() if d!=s}; out=[]
    while pending:
        sink=next((d for d in sorted(pending) if d not in pending.values()),None)
        if sink is not None:
            out.append((sink,pending.pop(sink)));continue
        pivot=min(pending);out.append((N,pivot));d=pivot
        while True:
            s=pending.pop(d)
            if s==pivot:out.append((d,N));break
            out.append((d,s));d=s
    return out

def emit(name,cells,plans,mutant=False):
    # rdi points at input/output six payloads, esi selects edge.
    # Four disjoint spill cells and one private scratch, 48-byte frame.
    a=['.text',f'.globl {name}',f'{name}:','subq $48, %rsp']
    def move(d,s):return [f'movq {s}, %r11',f'movq %r11, {d}']
    slot=lambda i:f'{8*i}(%rsp)'
    for i in range(4):a+=move(slot(cells[i]),f'{8*(i+1)}(%rdi)')
    a+=['testl %esi, %esi',f'jne .L{name}_true']
    for d,s in plans[1 if mutant else 0]:a+=move(slot(d),slot(s))
    a+=[f'jmp .L{name}_join',f'.L{name}_true:']
    for d,s in plans[0 if mutant else 1]:a+=move(slot(d),slot(s))
    a+=[f'.L{name}_join:']
    for i,j in [(3,4),(4,5),(5,6)]:a+=move(f'{8*j}(%rdi)',slot(cells[i]))
    return a+['addq $48, %rsp','ret']

def run():
    lines=[]; cases=[]; rejected=cyclic_edges=identity_edges=0
    for cells in I.product(range(N),repeat=6):
        if not valid(cells):rejected+=1;continue
        plans=[schedule({cells[4]:cells[p],cells[5]:cells[q]}) for p,q in SOURCES]
        cyclic_edges+=sum(any(d==N for d,s in plan) for plan in plans)
        identity_edges+=sum(not plan for plan in plans)
        for mut in (False,True):
            name=f'f{len(cases)}';lines+=emit(name,cells,plans,mut);cases.append((name,mut))
    lines+=['.section .note.GNU-stack,"",@progbits']
    baseline=detected=0
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(lines)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,mut in cases:
            f=getattr(lib,name);f.argtypes=[C.POINTER(C.c_uint64),C.c_int32];f.restype=None
            for payload,edge in I.product(PAYLOADS,(0,1)):
                a,b,c,d=payload;out=(C.c_uint64*8)(G,a,b,c,d,0,0,MASK^G)
                f(out,edge);u,v=SOURCES[edge];expected=(G,a,b,c,d,payload[u],payload[v],MASK^G)
                if mut:assert tuple(out)!=expected;(detected:=detected+1)
                else:assert tuple(out)==expected,(name,edge,tuple(out),expected);(baseline:=baseline+1)
    print(json.dumps(dict(configurations=N**6,accepted=len(cases)//2,rejected=rejected,cyclic_edges=cyclic_edges,identity_edges=identity_edges,native_calls=baseline,wrong_edge_detected=detected),sort_keys=True))

if __name__=='__main__':run()
