#!/usr/bin/env python3
"""Native/Wasm reference for checked scaling by 2**k, not Atto-emitted code."""
import ctypes
from pathlib import Path
import random
import subprocess
import tempfile

MIN, MAX = -(1 << 63), (1 << 63) - 1
C = r'''typedef unsigned long long U;
typedef long long I;
int scale_status(I a, unsigned k) {
    if (k >= 64) return 2;
    U mag = a < 0 ? 0ULL-(U)a : (U)a;
    U limit = a < 0 ? (1ULL<<63) : ((1ULL<<63)-1);
    return mag > (limit >> k);
}
U scale_bits(I a, unsigned k) {
    if (scale_status(a,k)) return 0;
    return (U)a << k;
}'''
JS = r'''const fs = require('node:fs');
const w = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(process.argv[2]))).exports;
for (const line of fs.readFileSync(0,'utf8').trim().split('\n')) {
    const [a,k] = line.split(' ');
    const status = w.scale_status(BigInt(a),Number(k));
    console.log(status ? `${status}` : `0:${w.scale_bits(BigInt(a),Number(k))}`);
}'''


def run(args, **kwargs):
    p = subprocess.run(args, check=True, capture_output=True, text=True, timeout=60, **kwargs)
    if p.stderr.strip():
        raise RuntimeError((args[0], p.stderr))
    return p.stdout


def main():
    rng = random.Random(0x4154544f)
    rows = set()
    for k in range(64):
        low, high = MIN//(1<<k), MAX//(1<<k)
        values = {MIN, MAX, -1, 0, 1, low, high, low-1, low+1, high-1, high+1}
        values.update(rng.randint(MIN,MAX) for _ in range(256))
        rows.update((a,k) for a in values if MIN <= a <= MAX)
    rows.update((a,k) for a in (MIN,-1,0,1,MAX) for k in (64,65,127,4294967295))
    rows = sorted(rows)
    def expected(a,k):
        if k >= 64:
            return '2'
        p = a*(1<<k)
        return f'0:{p}' if MIN <= p <= MAX else '1'
    want = [expected(a,k) for a,k in rows]
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp)
        (p/'scale.c').write_text(C)
        (p/'scale.cjs').write_text(JS)
        run(['cc','-O2','-Wall','-Wextra','-Werror','-shared','-fPIC','-fsanitize=undefined','-fno-sanitize-recover=all',str(p/'scale.c'),'-o',str(p/'scale.so')])
        run(['clang','--target=wasm32','-O2','-Wall','-Wextra','-Werror','-nostdlib','-Wl,--no-entry','-Wl,--export=scale_status','-Wl,--export=scale_bits',str(p/'scale.c'),'-o',str(p/'scale.wasm')])
        lib = ctypes.CDLL(str(p/'scale.so'))
        lib.scale_status.argtypes = [ctypes.c_int64,ctypes.c_uint32]
        lib.scale_status.restype = ctypes.c_int
        lib.scale_bits.argtypes = [ctypes.c_int64,ctypes.c_uint32]
        lib.scale_bits.restype = ctypes.c_int64
        native = []
        for a,k in rows:
            status = lib.scale_status(a,k)
            native.append(str(status) if status else f'0:{lib.scale_bits(a,k)}')
        wasm = run(['node',str(p/'scale.cjs'),str(p/'scale.wasm')],input=''.join(f'{a} {k}\n' for a,k in rows)).splitlines()
        for name, got in [('native',native),('wasm',wasm)]:
            if len(got) != len(want):
                raise RuntimeError((name,len(got),len(want)))
            for row, actual, correct in zip(rows,got,want):
                if actual != correct:
                    raise RuntimeError((name,row,actual,correct))
            print(f'{name}: {len(got)} matched')
    print(f'SCALE_POW2_PASS cases={len(rows)} comparisons={2*len(rows)} overflow={want.count("1")} invalid={want.count("2")} representable={sum(s.startswith("0:") for s in want)}')

if __name__ == '__main__':
    main()
