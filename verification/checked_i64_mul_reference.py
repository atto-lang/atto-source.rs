#!/usr/bin/env python3
"""Executable host reference, not Atto compiler or guest qualification."""
import pathlib
import random
import subprocess
import tempfile

C = r'''
typedef unsigned long long U;
typedef long long I;
_Static_assert(sizeof(U) == 8 && sizeof(I) == 8, "64-bit ABI required");
static U magnitude(I x) { return x < 0 ? 0ULL - (U)x : (U)x; }
int overflow(I a, I b) {
    U x = magnitude(a), y = magnitude(b);
    U limit = ((a < 0) != (b < 0)) ? (1ULL << 63) : ((1ULL << 63) - 1);
    return y != 0 && x > limit / y;
}
U product_bits(I a, I b) { return (U)a * (U)b; }
#ifdef NATIVE
#include <stdio.h>
int main(void) {
    I a, b;
    int n;
    while ((n = scanf("%lld %lld", &a, &b)) == 2) {
        if (overflow(a, b)) puts("overflow");
        else printf("%llu\n", product_bits(a, b));
    }
    return n == EOF && !ferror(stdin) && !ferror(stdout) ? 0 : 2;
}
#endif
'''
JS = r'''
import fs from 'node:fs';
import assert from 'node:assert/strict';
const mod = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const {overflow, product_bits} = (await WebAssembly.instantiate(mod)).exports;
for (const line of fs.readFileSync(0, 'utf8').trimEnd().split('\n')) {
  const [a,b] = line.split(' ').map(BigInt);
  const wide = a*b;
  const roundtrip = BigInt.asIntN(64,wide);
  const js = wide === roundtrip ? BigInt.asUintN(64,wide).toString() : 'overflow';
  const status = overflow(a,b);
  assert.ok(status === 0 || status === 1);
  const wasm = status ? 'overflow' : BigInt.asUintN(64,product_bits(a,b)).toString();
  console.log(wasm + ' ' + js);
}
'''
LO, HI = -(1 << 63), (1 << 63) - 1
MASK = (1 << 64) - 1
SEED = 271828


def corpus():
    rng = random.Random(SEED)
    edges = [LO, LO+1, -(1<<62), -3037000501, -3037000500, -3037000499,
             -2, -1, 0, 1, 2, 3037000499, 3037000500, 3037000501,
             1<<62, HI-1, HI]
    yield from ((a,b) for a in edges for b in edges)
    for _ in range(10000):
        yield rng.randint(LO, HI), rng.randint(LO, HI)
    for _ in range(10000):
        yield rng.randint(LO, HI), rng.randint(-3, 3)
    for _ in range(10000):
        yield (rng.choice((-1,1)) * (3037000500+rng.randint(-100,100)),
               rng.choice((-1,1)) * (3037000500+rng.randint(-100,100)))


def run(argv, **kw):
    return subprocess.run(argv, check=True, text=True, timeout=120, **kw)


def main():
    pairs = list(corpus())
    assert len(pairs) == 30289
    data = ''.join(f'{a} {b}\n' for a,b in pairs)
    expected = ['overflow' if not LO <= a*b <= HI else str((a*b) & MASK) for a,b in pairs]
    with tempfile.TemporaryDirectory(prefix='atto-i64-mul-') as name:
        d = pathlib.Path(name)
        c, js, native, wasm = (d / p for p in ('ref.c','ref.mjs','ref','ref.wasm'))
        c.write_text(C, encoding='utf-8')
        js.write_text(JS, encoding='utf-8')
        flags = ['clang','-std=c17','-Wall','-Wextra','-Werror','-O2']
        run(flags + ['-DNATIVE','-fsanitize=undefined','-fno-sanitize-recover=all',str(c),'-o',str(native)])
        run(flags + ['--target=wasm32-unknown-unknown','-nostdlib','-Wl,--no-entry',
                     '-Wl,--export=overflow','-Wl,--export=product_bits',str(c),'-o',str(wasm)])
        n = run([str(native)], input=data, capture_output=True)
        w = run(['node',str(js),str(wasm)], input=data, capture_output=True)
        assert not n.stderr and not w.stderr, (n.stderr,w.stderr)
        nr, wr = n.stdout.splitlines(), w.stdout.splitlines()
        assert len(nr) == len(wr) == len(expected), (len(nr),len(wr),len(expected))
        for i, (want, got, combined) in enumerate(zip(expected,nr,wr)):
            assert got == want, ('native',pairs[i],want,got)
            assert combined == want + ' ' + want, ('wasm/js',pairs[i],want,combined)
    # Independent defective classifications must be rejected by this corpus.
    symmetric_positive = symmetric_negative = wrapping_only = 0
    for (a,b), want in zip(pairs,expected):
        m = abs(a)*abs(b)
        symmetric_positive += (m > HI) != (want == 'overflow')
        symmetric_negative += (m > -LO) != (want == 'overflow')
        wrapping_only += want == 'overflow'
    assert min(symmetric_positive,symmetric_negative,wrapping_only) > 0
    print(f'I64_MUL_REFERENCE_PASS cases={len(pairs)} comparisons={3*len(pairs)} '
          f'overflow={expected.count("overflow")} admitted={len(pairs)-expected.count("overflow")} '
          f'mutants={symmetric_positive},{symmetric_negative},{wrapping_only} seed={SEED}')


if __name__ == '__main__':
    main()
