#!/usr/bin/env python3
"""Independent x86-64 typed transfers; not production Atto lowering."""
import ctypes as C
import itertools as I
import json
import subprocess as S
import tempfile
from pathlib import Path

MASK = (1 << 64) - 1
G = 0x1122334455667788
INITIAL = (0x1122334455667700, 0xfedcba9876543210, 0x7ff8000000000001,
           0x8000000000000000, 0xdeadbeef12345600, 0x11223344aabbcc00,
           0x89abcdef01234500, 0xffeeddccbbaa9900)
PAYLOAD = (0, 1, MASK, 1 << 63, 0x7ff8000000000001, 0x7ff0000000000000,
           0x0000000000000001, 0x0123456789abcdef)
LOC = ('%r8', '%r9', '%xmm0', '%xmm1', '0(%rsp)', '8(%rsp)', '16(%rsp)', '24(%rsp)')
LOW = {'%r8': '%r8b', '%r9': '%r9b', '%r11': '%r11b'}

def mem(i): return i >= 4

def emit(name, k, s, d, mutant=None):
    a = ['.text', f'.globl {name}', f'{name}:', 'subq $32, %rsp']
    for i, loc in enumerate(LOC):
        src = f'{8*(i+1)}(%rdi)'
        if mem(i): a += [f'movq {src}, %r11', f'movq %r11, {loc}']
        else: a += [f'movq {src}, {loc}']
    def move(x, y, xm, ym):
        if k == 'bool':
            if xm and ym: return move(x, '%r11', True, False) + move('%r11', y, False, True)
            if xm: return [f'movb {x}, {LOW[y]}'] if mutant == 'partial_load' else [f'movzbq {x}, {y}']
            if ym: return [f'movq {x}, {y}'] if mutant == 'wide_store' else [f'movb {LOW[x]}, {y}']
            return [f'movq {x}, {y}']
        if xm and ym:
            t = '%xmm2' if k == 'f64' else '%r11'
            return move(x, t, True, False) + move(t, y, False, True)
        op = ('movss' if mutant == 'narrow_float' else 'movsd') if k == 'f64' else 'movq'
        return [f'{op} {x}, {y}']
    if s != d: a += move(LOC[s], LOC[d], mem(s), mem(d))
    for i, loc in enumerate(LOC):
        dst = f'{8*(i+1)}(%rdi)'
        if mem(i): a += [f'movq {loc}, %r11', f'movq %r11, {dst}']
        else: a += [f'movq {loc}, {dst}']
    return a + ['addq $32, %rsp', 'ret']

def run():
    asm, baseline, mutants = [], [], []
    rejected = configurations = 0
    for k in ('bool', 'i64', 'f64'):
        places = (2,3,4,5,6,7) if k == 'f64' else (0,1,4,5,6,7)
        for s,d,allow in I.product(places,places,(False,True)):
            configurations += 1
            if s != d and mem(s) and mem(d) and not allow:
                rejected += 1; continue
            n = f'f{len(baseline)}'; asm += emit(n,k,s,d); baseline.append((n,k,s,d))
            if s == d or not allow: continue
            for m in (('wide_store', 'partial_load') if k == 'bool' else ('narrow_float',) if k == 'f64' else ()):
                # Test only the affected class of operation. A memory-memory
                # partial-load mutant would use an uninitialized temp, so skip it.
                if m == 'wide_store' and not mem(d): continue
                if m == 'partial_load' and not (mem(s) and not mem(d)): continue
                n = f'm{len(mutants)}'; asm += emit(n,k,s,d,m); mutants.append((n,k,s,d,m))
    asm += ['.section .note.GNU-stack,"",@progbits']
    calls = 0; detected = {}; equivalent = {}
    with tempfile.TemporaryDirectory() as t:
        p = Path(t); (p/'ref.s').write_text('\n'.join(asm)+'\n')
        S.run(['clang','-shared','-fPIC',str(p/'ref.s'),'-o',str(p/'ref.so')],check=True,timeout=60)
        lib = C.CDLL(str(p/'ref.so'))
        def compare(n,k,s,d,payload):
            state = list(INITIAL)
            state[s] = ((state[s] & ~255) | payload) if k == 'bool' and mem(s) else payload
            expect = state.copy()
            expect[d] = ((state[d] & ~255) | payload) if k == 'bool' and mem(d) else payload
            out = (C.c_uint64*10)(G,*state,MASK^G)
            f = getattr(lib,n); f.argtypes=[C.POINTER(C.c_uint64)]; f.restype=None; f(out)
            return tuple(out) == (G,*expect,MASK^G)
        for n,k,s,d in baseline:
            for v in ((0,1) if k == 'bool' else PAYLOAD):
                assert compare(n,k,s,d,v),(n,k,s,d,v); calls += 1
        for n,k,s,d,m in mutants:
            for v in ((0,1) if k == 'bool' else PAYLOAD):
                dest = equivalent if compare(n,k,s,d,v) else detected
                dest[m] = dest.get(m,0)+1
    assert set(detected)=={'wide_store','partial_load','narrow_float'}
    print(json.dumps(dict(configurations=configurations,accepted=len(baseline),rejected=rejected,calls=calls,mutant_functions=len(mutants),detected=detected,equivalent=equivalent),sort_keys=True))
if __name__=='__main__': run()
