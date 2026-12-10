#!/usr/bin/env python3
"""Exhaustive four-bit abstraction model; not execution of the Rust compiler."""
from itertools import product
LO, HI = -8, 7
VALUES = range(LO, HI+1)
OPS = ('+', '-', '*')

def math(op, x, y):
    if op == '+': return x+y
    if op == '-': return x-y
    return x*y

def oracle(op, x, y):
    n = math(op, x, y)
    return n if LO <= n <= HI else 'overflow'

def abstract(op, x, y):
    if x == 'overflow' or y == 'overflow': return 'overflow'
    if x is None or y is None: return None
    n = math(op, x, y)
    # Independent narrow signed representation, not the interval oracle.
    wrapped = ((n + 8) & 15) - 8
    return wrapped if wrapped == n else 'overflow'

def main():
    count = rejected = known = unknown = 0
    mutants = [0, 0]
    for op1, op2, a, b, c, mask in product(OPS, OPS, VALUES, VALUES, VALUES, range(8)):
        first = oracle(op1, a, b)
        second = first if first == 'overflow' else oracle(op2, first, c)
        x, y, z = (v if mask & (1 << i) else None for i,v in enumerate((a,b,c)))
        ab = abstract(op1, x, y)
        result = abstract(op2, ab, z)
        if result == 'overflow':
            assert second == 'overflow'
            rejected += 1
        elif result is not None:
            assert second == result
            known += 1
        else:
            unknown += 1
        # The first operation is an eager, unused initializer. If it fails,
        # returning c is not equivalent. A dynamic parent must not hide a
        # statically known failed child.
        if ab == 'overflow' and first == 'overflow': mutants[0] += 1
        if ab == 'overflow' and z is None: mutants[1] += 1
        count += 1
    assert count == 294912 and rejected + known + unknown == count
    assert all(mutants)
    print(f'STATIC_ADMISSION_MODEL_PASS cases={count} rejected={rejected} known={known} unknown={unknown} mutants={mutants}')

if __name__ == '__main__': main()
