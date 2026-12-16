#!/usr/bin/env python3
"""Independent checked-i64 arithmetic oracle; does not run an Atto compiler."""
import hashlib
import itertools
import pathlib
import subprocess
import tempfile

MIN, MAX = -(1 << 63), (1 << 63) - 1
FIXTURES = {
    'checked-add-overflow.atto': ('eed3113842125b1d2a295a11e3cc01a5c1e3da00', '+', MAX, 1),
    'checked-sub-overflow.atto': ('3f80e2eff35147984b040eb0a0215b439d20d09b', '-', MIN, 1),
    'checked-mul-overflow.atto': ('e608942c7e84fddb6ad7ca119a4a11d88aa9434b', '*', 3037000500, 3037000500),
    'eager-unused-overflow.atto': ('ff0c520f2bc2efcc3daf032eb61fddc8f0c91d48', '+', MAX, 1),
}
C = r'''#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
int main(void) {
  char op; int64_t a, b, result;
  while (scanf(" %c %" SCNd64 " %" SCNd64, &op, &a, &b) == 3) {
    int overflow;
    switch (op) {
      case '+': overflow = __builtin_add_overflow(a,b,&result); break;
      case '-': overflow = __builtin_sub_overflow(a,b,&result); break;
      case '*': overflow = __builtin_mul_overflow(a,b,&result); break;
      default: return 2;
    }
    if (overflow) puts("overflow"); else printf("%" PRId64 "\n",result);
  }
  return 0;
}'''

def expected(op, a, b):
    value = {'+': lambda: a+b, '-': lambda: a-b, '*': lambda: a*b}[op]()
    return str(value) if MIN <= value <= MAX else 'overflow'


def main():
    root = pathlib.Path(__file__).resolve().parent / 'fixtures' / 'atto_scalar_checked_v1'
    for name, (sha, op, a, b) in FIXTURES.items():
        data = (root / name).read_bytes()
        assert hashlib.sha1(f'blob {len(data)}\0'.encode() + data).hexdigest() == sha, name
        assert expected(op, a, b) == 'overflow', name
    values = sorted({MIN, MIN+1, MIN+2, -(1<<62), -3037000500, -3037000499, -(1<<53)-1, -(1<<53), -2, -1, 0, 1, 2, (1<<53), (1<<53)+1, 3037000499, 3037000500, 1<<62, MAX-2, MAX-1, MAX})
    cases = list(itertools.product('+-*', values, values))
    want = [expected(*case) for case in cases]
    with tempfile.TemporaryDirectory() as tmp:
        src = pathlib.Path(tmp)/'oracle.c'
        exe = pathlib.Path(tmp)/'oracle'
        src.write_text(C)
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-O2',str(src),'-o',str(exe)],check=True)
        result = subprocess.run([str(exe)], input=''.join(f'{op} {a} {b}\n' for op,a,b in cases), text=True, capture_output=True, check=True)
        got = result.stdout.splitlines()
        assert len(got) == len(want)
        for case, actual, correct in zip(cases, got, want):
            assert actual == correct, (case, actual, correct)
    print(f'fixtures={len(FIXTURES)} arithmetic_cases={len(cases)} overflow={want.count("overflow")} in_range={len(want)-want.count("overflow")}')

if __name__ == '__main__':
    main()
