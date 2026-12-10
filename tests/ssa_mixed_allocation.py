#!/usr/bin/env python3
"""Independent mixed GPR/spill straight-line reference, not Rust emission."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path


def live_sets(src, ret):
    last = [-1]*len(src)
    for i,s in enumerate(src):
        if s>=0: last[s]=i
    last[ret]=len(src)
    return [{v for v in range(i) if last[v]>=i} for i in range(len(src)+1)] + [
        {i}|{v for v in range(i) if last[v]>i} for i in range(len(src))]


def allocate(kinds, sets, cap):
    edges=[set() for _ in kinds]
    for live in sets:
        for i in live: edges[i].update(live-{i})
    cells=[None]*len(kinds); widths=[]
    for i in sorted(range(len(kinds)),key=lambda v:(-len(edges[v]),v)):
        free=lambda c: all(cells[j]!=c for j in edges[i])
        c=next((('r',r) for r in range(cap) if free(('r',r))),None)
        if c is None:
            c=next((('s',s) for s,w in enumerate(widths) if w==kinds[i] and free(('s',s))),None)
            if c is None: c=('s',len(widths));widths.append(kinds[i])
        cells[i]=c
    return cells,widths


def verify(kinds,sets,cells,widths,cap):
    return (len(cells)==len(kinds) and all((bank=='r' and 0<=n<cap) or
        (bank=='s' and 0<=n<len(widths) and widths[n]==kinds[i]) for i,(bank,n) in enumerate(cells))
        and all(len({cells[v] for v in live})==len(live) for live in sets))


def emit(name,kinds,src,ret,cells,widths):
    offsets={};end=0
    for s in sorted(range(len(widths)),key=lambda s:(-widths[s],s)):
        offsets[s]=end;end+=widths[s]
    frame=(end+15)//16*16
    a=['.text',f'.globl {name}',f'{name}:']
    if frame:a.append(f'subq ${frame}, %rsp')
    def load(i):
        bank,n=cells[i]
        if bank=='r':return f'movq %r{8+n}, %r11'
        return f'{"movzbq" if kinds[i]==1 else "movq"} {offsets[n]}(%rsp), %r11'
    def store(i):
        bank,n=cells[i]
        if bank=='r':return f'movq %r11, %r{8+n}'
        return f'{"movb %r11b" if kinds[i]==1 else "movq %r11"}, {offsets[n]}(%rsp)'
    for i,s in enumerate(src):
        a.append(f'movq ${i%2 if kinds[i]==1 else 101+i}, %r11' if s<0 else load(s))
        a.append(store(i))
    a.extend([load(ret),'movq %r11, %rax'])
    if frame:a.append(f'addq ${frame}, %rsp')
    return a+['ret'],frame


def run():
    asm=[];cases=[];stats={c:{'frames':0,'zero_frames':0,'mixed':0,'rejected_aliases':0} for c in (0,1,2)}
    for kinds in I.product((1,8),repeat=4):
        for src in I.product(*(range(-1,i) for i in range(4))):
            if any(s>=0 and kinds[s]!=kinds[i] for i,s in enumerate(src)):continue
            for ret in range(4):
                sets=live_sets(src,ret);values=[]
                for i,s in enumerate(src):values.append(values[s] if s>=0 else i%2 if kinds[i]==1 else 101+i)
                for cap in stats:
                    cells,widths=allocate(kinds,sets,cap);assert verify(kinds,sets,cells,widths,cap)
                    name=f'f{len(cases)}';a,frame=emit(name,kinds,src,ret,cells,widths);asm+=a;cases.append((name,values[ret]))
                    r=stats[cap];r['frames']+=frame;r['zero_frames']+=frame==0;r['mixed']+=bool(widths) and any(b=='r' for b,n in cells)
                    for live in sets:
                        for i,j in I.combinations(sorted(live),2):
                            bad=cells.copy();bad[j]=bad[i];assert not verify(kinds,sets,bad,widths,cap);r['rejected_aliases']+=1
    asm.append('.section .note.GNU-stack,"",@progbits')
    with tempfile.TemporaryDirectory() as t:
        p=Path(t);(p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib=C.CDLL(str(p/'ref.so'))
        for name,v in cases:
            f=getattr(lib,name);f.argtypes=[];f.restype=C.c_uint64;assert f()==v,(name,v)
    print(json.dumps(dict(programs=len(cases)//3,native_calls=len(cases),modes=stats),sort_keys=True))

if __name__=='__main__':run()
