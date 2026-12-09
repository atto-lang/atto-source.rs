#!/usr/bin/env python3
"""Independent physical copy reference; not Atto production emitter output."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

N=4
MASK=(1<<64)-1
VALUES=(0x8000000000000000,0x7ff8000000000001,0xffffffffffffffff,0x0123456789abcdef)
COUNTS=(0,1,2,7)
G=0x1122334455667788

def schedule(mapping, scratch):
    p={d:s for d,s in enumerate(mapping) if s>=0 and d!=s}
    out=[]
    while p:
        sink=next((d for d in sorted(p) if d not in p.values()),None)
        if sink is not None:
            out.append((sink,p.pop(sink)));continue
        if not scratch:return None
        pivot=min(p);out.append((N,pivot));d=pivot
        while True:
            s=p.pop(d)
            if s==pivot:out.append((d,N));break
            out.append((d,s));d=s
    return out

def cyclic(mapping):
    # Independent functional graph cycle criterion; identities are no-ops.
    for start in range(N):
        seen=set();v=start
        while mapping[v]>=0 and mapping[v]!=v:
            if v in seen:return True
            seen.add(v);v=mapping[v]
    return False

def expected(mapping, state, n):
    for _ in range(n):state=tuple(state[s] if s>=0 else state[d] for d,s in enumerate(mapping))
    return state

def function(name, locs, moves):
    # Args: rdi=input/output array with canaries, esi=iteration count.
    # Two physical caller-saved registers and two frame cells, distinct scratch.
    scratch='0(%rsp)';locs=[*locs,scratch]
    def move(d,s):
        if '(' in d and '(' in s:return [f'  movq {s}, %r11',f'  movq %r11, {d}']
        return [f'  movq {s}, {d}']
    a=['.text',f'.globl {name}',f'.type {name},@function',f'{name}:','  subq $32, %rsp']
    for i in range(N):a+=move(locs[i],f'{8*(i+1)}(%rdi)')
    a+=['  testl %esi, %esi',f'  je .L{name}_end',f'.L{name}_loop:']
    for d,s in moves:a+=move(locs[d],locs[s])
    a+=['  decl %esi',f'  jne .L{name}_loop',f'.L{name}_end:']
    for i in range(N):a+=move(f'{8*(i+1)}(%rdi)',locs[i])
    a+=['  addq $32, %rsp','  ret',f'.size {name}, .-{name}']
    return a

def run():
    maps=list(I.product(range(-1,N),repeat=N)); layouts=[]
    for regs in I.combinations(range(N),2):
        r=iter(('%r8','%r9'));s=iter(('8(%rsp)','16(%rsp)'))
        layouts.append([next(r) if i in regs else next(s) for i in range(N)])
    lines=[];cases=[];without=withscratch=0;cycles=0;mutants=[];ops=0
    for m in maps:
        for allow in (False,True):
            q=schedule(m,allow)
            assert (q is None)==(not allow and cyclic(m))
            if q is None:without+=1;continue
            assert len(q)<=2*sum(s>=0 and d!=s for d,s in enumerate(m))
            if allow:withscratch+=1
            else:cycles+=1
            for loc in layouts:
                name=f'f{len(cases)}';lines+=function(name,loc,q);cases.append((name,m));ops+=len(q)
                if q and allow:
                    # Drop the first instruction, but never read uninitialized scratch.
                    bad=q[1:]
                    if q[0][0]!=N: # first was a move, not save
                        mn=f'm{len(mutants)}';lines+=function(mn,loc,bad);mutants.append((mn,m))
    lines+=['.section .note.GNU-stack,"",@progbits']
    calls=detected=mutant_calls=0
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(lines)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        def invoke(name,n):
            f=getattr(lib,name);f.argtypes=[C.POINTER(C.c_uint64),C.c_uint32];f.restype=None
            v=(C.c_uint64*(N+2))(G,*VALUES,MASK^G);f(v,n)
            return tuple(v)
        for name,m in cases:
            for n in COUNTS:
                assert invoke(name,n)==(G,*expected(m,VALUES,n),MASK^G),(name,m,n)
                calls+=1
        for name,m in mutants:
            # One iteration exposes every dropped nonidentity write with distinct tokens.
            assert invoke(name,1)!=(G,*expected(m,VALUES,1),MASK^G),(name,m)
            mutant_calls+=1;detected+=1
    print(json.dumps(dict(maps=len(maps),scratch_allowed=withscratch,no_scratch_accepted=cycles,no_scratch_rejected=without,layouts=len(layouts),functions=len(cases),native_calls=calls,scheduled_ops=ops,mutant_calls=mutant_calls,detected=detected)))

if __name__=='__main__':run()
