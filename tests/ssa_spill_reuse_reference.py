#!/usr/bin/env python3
"""Independent straight-line typed spill reuse reference (not Rust output)."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path


def groups(src, ret):
    # Independent suffix-use oracle: a defined value stays live until its last read.
    last = [-1]*len(src)
    for i,s in enumerate(src):
        if s>=0: last[s]=i
    last[ret]=len(src)
    return [{v for v in range(i) if last[v]>=i} for i in range(len(src)+1)] + [
        {i}|{v for v in range(i) if last[v]>i} for i in range(len(src))]


def assign(kinds, sets, reuse):
    n=len(kinds); edges=[set() for _ in kinds]
    for live in sets:
        for i in live: edges[i].update(live-{i})
    cells=[None]*n; types=[]
    for i in sorted(range(n),key=lambda v:(-len(edges[v]),v)):
        slot=next((s for s,k in enumerate(types) if reuse and k==kinds[i] and
                   all(cells[j]!=s for j in edges[i])),None)
        if slot is None: slot=len(types);types.append(kinds[i])
        cells[i]=slot
    return cells,types


def verify(kinds, sets, cells, types):
    return (len(cells)==len(kinds) and all(0<=s<len(types) and kinds[i]==types[s] for i,s in enumerate(cells))
            and all(len({cells[v] for v in live})==len(live) for live in sets))


def emit(name,kinds,src,ret,cells,types):
    offsets={};end=0
    for s in sorted(range(len(types)),key=lambda s:(-types[s],s)):
        offsets[s]=end;end+=types[s]
    frame=(end+15)//16*16
    a=['.text',f'.globl {name}',f'{name}:',f'subq ${frame}, %rsp']
    addr=lambda i:f'{offsets[cells[i]]}(%rsp)'
    for i,s in enumerate(src):
        if s<0:a.append(f'movq ${i%2 if kinds[i]==1 else 101+i}, %r11')
        else:a.append(f'{"movzbq" if kinds[i]==1 else "movq"} {addr(s)}, %r11')
        a.append(f'{"movb %r11b" if kinds[i]==1 else "movq %r11"}, {addr(i)}')
    a.extend([f'{"movzbq" if kinds[ret]==1 else "movq"} {addr(ret)}, %rax',f'addq ${frame}, %rsp','ret'])
    return a,frame


def run():
    asm=[];cases=[];reduced=old_total=new_total=slot_reductions=mutants=0
    for kinds in I.product((1,8),repeat=4):
        for src in I.product(*(range(-1,i) for i in range(4))):
            if any(s>=0 and kinds[s]!=kinds[i] for i,s in enumerate(src)):continue
            for ret in range(4):
                sets=groups(src,ret);values=[]
                for i,s in enumerate(src):values.append(values[s] if s>=0 else i%2 if kinds[i]==1 else 101+i)
                layouts=[]
                for reuse in (False,True):
                    cells,types=assign(kinds,sets,reuse);assert verify(kinds,sets,cells,types)
                    name=f'f{len(cases)}';a,frame=emit(name,kinds,src,ret,cells,types);asm+=a;cases.append((name,values[ret]));layouts.append((frame,len(types)))
                    if reuse:
                        for live in sets:
                            for i,j in I.combinations(sorted(live),2):
                                bad=cells.copy();bad[j]=bad[i];assert not verify(kinds,sets,bad,types);mutants+=1
                (a,x),(b,y)=layouts;assert b<=a and y<=x
                reduced+=b<a;slot_reductions+=y<x;old_total+=a;new_total+=b
    asm.append('.section .note.GNU-stack,"",@progbits')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(asm)+'\n');S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,v in cases:
            f=getattr(lib,name);f.argtypes=[];f.restype=C.c_uint64;assert f()==v,(name,v)
    print(json.dumps(dict(programs=len(cases)//2,native_calls=len(cases),smaller_frames=reduced,slot_reductions=slot_reductions,old_bytes=old_total,new_bytes=new_total,invalid_aliases_rejected=mutants),sort_keys=True))

if __name__=='__main__':run()
