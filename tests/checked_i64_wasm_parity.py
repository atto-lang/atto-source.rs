#!/usr/bin/env python3
"""Host C and WebAssembly add/sub/neg parity; not Atto compiler execution."""
import ctypes
import itertools
from pathlib import Path
import random
import subprocess
import tempfile

MIN, MAX = -(1 << 63), (1 << 63) - 1
C = r'''typedef long long I;
int overflow(int op, I a, I b) {
    I result;
    if (op == 0) return __builtin_add_overflow(a, b, &result);
    if (op == 1) return __builtin_sub_overflow(a, b, &result);
    return __builtin_sub_overflow((I)0, a, &result);
}
I value(int op, I a, I b) {
    I result;
    if (op == 0) { if (__builtin_add_overflow(a, b, &result)) return 0; }
    else if (op == 1) { if (__builtin_sub_overflow(a, b, &result)) return 0; }
    else { if (__builtin_sub_overflow((I)0, a, &result)) return 0; }
    return result;
}'''
JS = r'''const fs = require('node:fs');
const wasm = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(process.argv[2])));
const {overflow, value} = wasm.exports;
for (const line of fs.readFileSync(0,'utf8').trim().split('\n')) {
    const [op,a,b] = line.split(' ').map(BigInt);
    console.log(overflow(Number(op),a,b) ? 'overflow' : value(Number(op),a,b).toString());
}'''


def run(args, **kwargs):
    result = subprocess.run(args, check=True, capture_output=True, text=True, timeout=60, **kwargs)
    if result.stderr.strip():
        raise RuntimeError((args[0], result.stderr))
    return result.stdout


def cases():
    edge = [MIN, MIN+1, MIN+2, -(1<<62), -(1<<53)-1, -1, 0, 1, (1<<53)+1, 1<<62, MAX-2, MAX-1, MAX]
    pairs = set(itertools.product(edge, repeat=2))
    rng = random.Random(0x4154544f)
    for _ in range(2048):
        a = rng.randint(MIN, MAX)
        pairs.add((a, rng.randint(MIN, MAX)))
        for bound in (MIN, MAX):
            for delta in (-1, 0, 1):
                for b in (bound-a+delta, a-bound+delta):
                    if MIN <= b <= MAX:
                        pairs.add((a,b))
    return [(op,a,b) for a,b in sorted(pairs) for op in (0,1)] + [(2,a,0) for a in sorted({a for a,b in pairs} | set(edge))]


def expected(op,a,b):
    result = (a+b, a-b, -a)[op]
    return str(result) if MIN <= result <= MAX else 'overflow'


def main():
    rows = cases()
    want = [expected(*row) for row in rows]
    with tempfile.TemporaryDirectory() as tmp:
        p = Path(tmp)
        (p/'oracle.c').write_text(C)
        (p/'oracle.cjs').write_text(JS)
        run(['cc','-O2','-Wall','-Wextra','-Werror','-shared','-fPIC',str(p/'oracle.c'),'-o',str(p/'oracle.so')])
        run(['clang','--target=wasm32','-O2','-Wall','-Wextra','-Werror','-nostdlib','-Wl,--no-entry','-Wl,--export=overflow','-Wl,--export=value',str(p/'oracle.c'),'-o',str(p/'oracle.wasm')])
        lib = ctypes.CDLL(str(p/'oracle.so'))
        for fn, result in [(lib.overflow,ctypes.c_int),(lib.value,ctypes.c_longlong)]:
            fn.argtypes = [ctypes.c_int,ctypes.c_longlong,ctypes.c_longlong]
            fn.restype = result
        native = ['overflow' if lib.overflow(*row) else str(lib.value(*row)) for row in rows]
        wasm = run(['node',str(p/'oracle.cjs'),str(p/'oracle.wasm')], input=''.join(f'{op} {a} {b}\n' for op,a,b in rows)).splitlines()
        for name,actual in [('native',native),('wasm',wasm)]:
            if len(actual) != len(want):
                raise RuntimeError((name,len(actual),len(want)))
            for row,got,correct in zip(rows,actual,want):
                if got != correct:
                    raise RuntimeError((name,row,got,correct))
            print(f'{name}: {len(actual)} matched')
    print(f'WASM_I64_PARITY_PASS cases={len(rows)} comparisons={2*len(rows)} overflow={want.count("overflow")} representable={len(want)-want.count("overflow")}')


if __name__ == '__main__':
    main()
