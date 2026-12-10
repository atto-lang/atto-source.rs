#!/usr/bin/env python3
"""Freestanding native/Wasm checked multiply reference; not Atto-generated code."""
import ctypes
import itertools
from pathlib import Path
import random
import subprocess
import tempfile

MIN, MAX = -(1 << 63), (1 << 63) - 1
C = r'''typedef unsigned long long U;
typedef long long I;
static U magnitude(I x) { U u = (U)x; return x < 0 ? 0ULL-u : u; }
int mul_overflow(I a, I b) {
    U x = magnitude(a), y = magnitude(b);
    U limit = ((a < 0) != (b < 0)) ? (1ULL<<63) : ((1ULL<<63)-1);
    return y != 0 && x > limit/y;
}
U mul_bits(I a, I b) {
    if (mul_overflow(a,b)) return 0;
    return (U)a * (U)b;
}'''
JS = r'''const fs = require('node:fs');
const w = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(process.argv[2]))).exports;
for (const row of fs.readFileSync(0,'utf8').trim().split('\n')) {
    const [a,b] = row.split(' ').map(BigInt);
    console.log(w.mul_overflow(a,b) ? 'overflow' : w.mul_bits(a,b).toString());
}'''

def run(cmd, **kwargs):
    p = subprocess.run(cmd, check=True, capture_output=True, text=True, timeout=60, **kwargs)
    if p.stderr.strip():
        raise RuntimeError((cmd[0],p.stderr))
    return p.stdout

def cases():
    edge = [MIN,MIN+1,MIN+2,-(1<<62),-3037000500,-3037000499,-(1<<53)-1,-1,0,1,(1<<53)+1,3037000499,3037000500,1<<62,MAX-2,MAX-1,MAX]
    pairs = set(itertools.product(edge,repeat=2))
    rng = random.Random(0x4154544f)
    for _ in range(4096):
        pairs.add((rng.randint(MIN,MAX),rng.randint(MIN,MAX)))
        a = rng.randint(1,MAX)
        for bound in (MAX,-MIN):
            q = bound//a
            for n in (q-1,q,q+1):
                for sa,sb in itertools.product((-1,1),repeat=2):
                    x,y=sa*a,sb*n
                    if MIN <= y <= MAX:
                        pairs.add((x,y)); pairs.add((y,x))
    return sorted(pairs)

def main():
    rows = cases()
    want = [str(a*b) if MIN <= a*b <= MAX else 'overflow' for a,b in rows]
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp)
        (p/'mul.c').write_text(C)
        (p/'mul.cjs').write_text(JS)
        run(['cc','-O2','-Wall','-Wextra','-Werror','-shared','-fPIC',str(p/'mul.c'),'-o',str(p/'mul.so')])
        run(['clang','--target=wasm32','-O2','-Wall','-Wextra','-Werror','-nostdlib','-Wl,--no-entry','-Wl,--export=mul_overflow','-Wl,--export=mul_bits',str(p/'mul.c'),'-o',str(p/'mul.wasm')])
        lib=ctypes.CDLL(str(p/'mul.so'))
        lib.mul_overflow.argtypes=[ctypes.c_int64,ctypes.c_int64]
        lib.mul_overflow.restype=ctypes.c_int
        lib.mul_bits.argtypes=[ctypes.c_int64,ctypes.c_int64]
        lib.mul_bits.restype=ctypes.c_uint64
        def signed(u):
            return u if u <= MAX else u-(1<<64)
        native=['overflow' if lib.mul_overflow(a,b) else str(signed(lib.mul_bits(a,b))) for a,b in rows]
        wasm=run(['node',str(p/'mul.cjs'),str(p/'mul.wasm')],input=''.join(f'{a} {b}\n' for a,b in rows)).splitlines()
        for name,actual in [('native',native),('wasm',wasm)]:
            if len(actual)!=len(want):
                raise RuntimeError((name,len(actual),len(want)))
            for row,got,expected in zip(rows,actual,want):
                if got!=expected:
                    raise RuntimeError((name,row,got,expected))
            print(f'{name}: {len(actual)} matched')
    print(f'WASM_I64_MUL_PASS cases={len(rows)} comparisons={2*len(rows)} overflow={want.count("overflow")} representable={len(want)-want.count("overflow")}')

if __name__=='__main__':
    main()
