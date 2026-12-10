#!/usr/bin/env python3
"""Independent host arithmetic parity; not Atto compiler execution."""
import itertools
import pathlib
import random
import subprocess
import tempfile

MIN, MAX = -(1 << 63), (1 << 63) - 1
C = r'''#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
int main(void) {
    int64_t a,b,r;
    while (scanf("%" SCNd64 " %" SCNd64,&a,&b)==2) {
        if (__builtin_mul_overflow(a,b,&r)) puts("overflow");
        else printf("%" PRId64 "\n",r);
    }
    return 0;
}'''
JAVA = '''import java.util.Scanner;
class MulOracle {
    public static void main(String[] args) {
        Scanner in = new Scanner(System.in);
        while (in.hasNextLong()) {
            long a = in.nextLong(), b = in.nextLong();
            try { System.out.println(Math.multiplyExact(a, b)); }
            catch (ArithmeticException e) { System.out.println("overflow"); }
        }
    }
}'''
JS = '''const fs = require('node:fs');
const lo = -(1n << 63n), hi = (1n << 63n)-1n;
for (const line of fs.readFileSync(0,'utf8').trim().split('\\n')) {
    const [a,b] = line.split(' ').map(BigInt);
    const p = a*b;
    console.log(p < lo || p > hi ? 'overflow' : p.toString());
}'''

def cases():
    edge = sorted({MIN,MIN+1,MIN+2,-(1<<62),-3037000500,-3037000499,-(1<<53)-1,-(1<<53),-2,-1,0,1,2,1<<53,(1<<53)+1,3037000499,3037000500,1<<62,MAX-2,MAX-1,MAX})
    rng = random.Random(0x4154544f)
    result = set(itertools.product(edge, repeat=2))
    for _ in range(4096):
        a = rng.randint(MIN,MAX)
        result.add((a,rng.randint(MIN,MAX)))
        a = rng.randint(1,MAX)
        for bound in (MAX,-MIN):
            q = bound//a
            for m in (q-1,q,q+1):
                for sa,sb in itertools.product((-1,1), repeat=2):
                    x,y = sa*a,sb*m
                    if MIN <= y <= MAX:
                        result.add((x,y)); result.add((y,x))
    return sorted(result)

def main():
    pairs = cases()
    want = [str(a*b) if MIN <= a*b <= MAX else 'overflow' for a,b in pairs]
    data = ''.join(f'{a} {b}\n' for a,b in pairs)
    with tempfile.TemporaryDirectory() as tmp:
        p = pathlib.Path(tmp)
        (p/'mul.c').write_text(C)
        (p/'MulOracle.java').write_text(JAVA)
        (p/'mul.cjs').write_text(JS)
        subprocess.run(['cc','-std=c11','-O2','-Wall','-Wextra','-Werror',str(p/'mul.c'),'-o',str(p/'mul')],check=True)
        subprocess.run(['javac',str(p/'MulOracle.java')],check=True)
        for name, cmd in [('C',[str(p/'mul')]),('Java',['java','-cp',tmp,'MulOracle']),('JS',['node',str(p/'mul.cjs')])]:
            got = subprocess.run(cmd,input=data,text=True,capture_output=True,check=True).stdout.splitlines()
            assert len(got)==len(want), (name,len(got),len(want))
            for pair, actual, expected in zip(pairs,got,want):
                assert actual==expected,(name,pair,actual,expected)
            print(f'{name}: {len(got)} matched')
    print(f'pairs={len(pairs)} overflow={want.count("overflow")} representable={len(want)-want.count("overflow")} comparisons={3*len(pairs)}')

if __name__ == '__main__':
    main()
