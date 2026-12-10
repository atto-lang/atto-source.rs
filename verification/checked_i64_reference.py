"""Cross-language host arithmetic reference; not Atto compiler/guest evidence."""
import itertools
import random
import subprocess
import tempfile
from pathlib import Path

MIN, MAX = -(1 << 63), (1 << 63) - 1
C = r'''
#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
int main(void) {
  int op; int64_t a,b,r;
  while (scanf("%d %" SCNd64 " %" SCNd64, &op,&a,&b)==3) {
    int bad;
    switch(op) {
      case 0: bad=__builtin_add_overflow(a,b,&r); break;
      case 1: bad=__builtin_sub_overflow(a,b,&r); break;
      case 2: bad=__builtin_mul_overflow(a,b,&r); break;
      case 3: bad=__builtin_sub_overflow((int64_t)0,a,&r); break;
      default: return 2;
    }
    if(bad) puts("overflow"); else printf("%" PRId64 "\n",r);
  }
  return ferror(stdin) ? 2 : 0;
}
'''
JAVA = r'''
import java.util.Scanner;
public class Checked {
  public static void main(String[] args) {
    Scanner in = new Scanner(System.in);
    while (in.hasNextInt()) {
      int op=in.nextInt(); long a=in.nextLong(),b=in.nextLong();
      try {
        long r = switch(op) {
          case 0 -> Math.addExact(a,b); case 1 -> Math.subtractExact(a,b);
          case 2 -> Math.multiplyExact(a,b); case 3 -> Math.negateExact(a);
          default -> throw new IllegalArgumentException();
        };
        System.out.println(r);
      } catch(ArithmeticException e) { System.out.println("overflow"); }
    }
  }
}
'''
JS = r'''
import fs from 'node:fs';
const lo=-(1n<<63n),hi=(1n<<63n)-1n;
for(const line of fs.readFileSync(0,'utf8').trim().split('\n')) {
  const [o,x,y]=line.split(' '),a=BigInt(x),b=BigInt(y);
  const r=[()=>a+b,()=>a-b,()=>a*b,()=>-a][Number(o)]();
  console.log(r<lo||r>hi?'overflow':String(r));
}
'''


def oracle(op,a,b):
    r = (a+b,a-b,a*b,-a)[op]
    return str(r) if MIN <= r <= MAX else 'overflow'


def main():
    values = sorted({MIN,MIN+1,MIN+2,-(1<<62),-3037000500,-3037000499,-(1<<32),-(1<<31),-2,-1,0,1,2,(1<<31)-1,1<<31,1<<32,3037000499,3037000500,1<<62,MAX-2,MAX-1,MAX})
    rng = random.Random(0xA770)
    cases = list(itertools.product(range(4),values,values))
    cases += [(op,rng.randint(MIN,MAX),rng.randint(MIN,MAX)) for op in range(4) for _ in range(2048)]
    expected = [oracle(*case) for case in cases]
    data = ''.join(f'{o} {a} {b}\n' for o,a,b in cases)
    with tempfile.TemporaryDirectory() as d:
        root=Path(d)
        for name,source in [('checked.c',C),('Checked.java',JAVA),('checked.mjs',JS)]:
            (root/name).write_text(source)
        subprocess.run(['clang','-std=c17','-Wall','-Wextra','-Werror','-fsanitize=undefined','-fno-sanitize-recover=all','checked.c','-o','checked'],cwd=root,check=True,timeout=60)
        subprocess.run(['javac','-Xlint:all','-Werror','Checked.java'],cwd=root,check=True,timeout=60)
        for label,cmd in [('clang',['./checked']),('java',['java','Checked']),('node',['node','checked.mjs'])]:
            result=subprocess.run(cmd,cwd=root,input=data,text=True,capture_output=True,check=True,timeout=60)
            assert not result.stderr, (label,result.stderr)
            actual=result.stdout.splitlines()
            assert len(actual)==len(expected), (label,len(actual),len(expected))
            for case,want,got in zip(cases,expected,actual):
                assert got==want,(label,case,want,got)
            print(f'{label}: {len(cases)} exact comparisons PASS')
    # Controls: truncation/wrap is not a checked result.
    mutants=sum(oracle(*c)=='overflow' for c in cases)
    assert mutants and oracle(0,MAX,1)=='overflow' and oracle(3,MIN,0)=='overflow'
    print(dict(cases=len(cases),comparisons=3*len(cases),overflow_cases=mutants))


if __name__=='__main__':
    main()
