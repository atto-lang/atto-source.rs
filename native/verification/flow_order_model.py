#!/usr/bin/env python3
"""Bounded reference model of scalar-flow traversal, not Rust execution."""
from itertools import product

def trees(n):
    if n == 1:
        return [('int',), ('name','a'), ('name','b'), ('call',)]
    result = [('neg', t) for t in trees(n-1)]
    for a in range(1,n-1):
        result.extend(('bin',x,y) for x,y in product(trees(a),trees(n-1-a)))
    return result

def recursive(t):
    k=t[0]
    if k=='int': return [('compute',)]
    if k=='name': return [('read',t[1]),('compute',)]
    if k=='call': raise ValueError('unsupported call')
    if k=='neg': return recursive(t[1])+[('compute',)]
    return recursive(t[1])+recursive(t[2])+[('compute',)]

def iterative(t,limit,mutant=0):
    pending=[(t,False)]
    out=[]
    def emit(op):
        if len(out)>=limit and mutant!=2: raise ValueError('budget')
        out.append(op)
    while pending:
        node,done=pending.pop()
        k=node[0]
        if k=='call': raise ValueError('unsupported call')
        if done or k=='int': emit(('compute',))
        elif k=='name': emit(('read',node[1])); emit(('compute',))
        elif k=='neg': pending.extend([(node,True),(node[1],False)])
        else:
            left,right=node[1:]
            if mutant==1: left,right=right,left
            pending.extend([(node,True),(right,False),(left,False)])
    return out

def outcome(fn):
    try: return fn()
    except ValueError: return None

def main():
    cases=accepted=rejected=order_witnesses=budget_witnesses=0
    for n in range(1,8):
        for t in trees(n):
            want=outcome(lambda:recursive(t))
            for cap in range(15):
                expected=want if want is not None and len(want)<=cap else None
                got=outcome(lambda:iterative(t,cap))
                assert got==expected,(t,cap,got,expected)
                cases+=1
                if expected is None: rejected+=1
                else: accepted+=1
                order_witnesses+=outcome(lambda:iterative(t,cap,1))!=expected
                budget_witnesses+=outcome(lambda:iterative(t,cap,2))!=expected
    assert order_witnesses and budget_witnesses
    print(f'FLOW_ORDER_PASS cases={cases} accepted={accepted} rejected={rejected} order_mutant={order_witnesses} budget_mutant={budget_witnesses}')
if __name__=='__main__': main()
