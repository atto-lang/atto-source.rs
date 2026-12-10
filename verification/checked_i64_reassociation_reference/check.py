import ctypes as c, itertools, json, subprocess
from pathlib import Path
root=Path(__file__).resolve().parent
lib=c.CDLL(str(root/'reference.so'))
for n,typ in [('checked_reassoc',c.c_int32),('checked_reassoc_value',c.c_int64)]:
    f=getattr(lib,n); f.argtypes=[c.c_int64]*3+[c.c_int32]; f.restype=typ
lo,hi=-(1<<63),(1<<63)-1
vals=[lo,lo+1,-2,-1,0,1,2,hi-1,hi]
def oracle(a,b,c,r):
    m=b+c if r else a+b
    if not lo<=m<=hi: return (0,0)
    t=a+b+c
    return (2,t) if lo<=t<=hi else (1,0)
rows=[]; count=[0,0,0]; asymmetric=0
for a,b,c in itertools.product(vals,repeat=3):
    asymmetric += (oracle(a,b,c,0)[0]==2)!=(oracle(a,b,c,1)[0]==2)
    for r in [0,1]:
        expected=oracle(a,b,c,r)
        actual=(lib.checked_reassoc(a,b,c,r),lib.checked_reassoc_value(a,b,c,r))
        assert actual==expected,(a,b,c,r,actual,expected)
        count[expected[0]]+=1
        rows.append([str(a),str(b),str(c),r,expected[0],str(expected[1])])
(root/'cases.json').write_text(json.dumps(rows))
print(dict(triples=len(rows)//2,orders=len(rows),native_assertions=2*len(rows),status_counts=count,asymmetric_triples=asymmetric))
