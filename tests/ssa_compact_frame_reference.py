#!/usr/bin/env python3
"""Independent compact frame oracle; not executed Rust compiler code."""
from itertools import product
import json


def align(n, a):
    return (n+a-1)//a*a


def pack(widths, scratch, compact):
    offsets = [None]*len(widths)
    cursor = 0
    order = sorted(range(len(widths)), key=lambda i: (-widths[i], i)) if compact else list(range(len(widths)))
    temp = None
    for i in order:
        if compact and scratch and temp is None and widths[i] == 1:
            temp = align(cursor, 8); cursor = temp+8
        cursor = align(cursor, widths[i]); offsets[i] = cursor; cursor += widths[i]
    if scratch and temp is None:
        temp = align(cursor, 8); cursor = temp+8
    return offsets, temp, align(cursor, 16)


def check(widths, scratch, frame):
    offsets, temp, size = frame
    if len(offsets)!=len(widths) or (temp is not None)!=scratch or size%16: return False
    cells = list(zip(offsets,widths)) + ([(temp,8)] if scratch else [])
    occupied=set()
    for start,w in cells:
        if start<0 or start%w or start+w>size: return False
        for byte in range(start,start+w):
            if byte in occupied: return False
            occupied.add(byte)
    return size == align(max(occupied,default=-1)+1,16)


def run():
    configs=smaller=old_total=new_total=mutants=0
    for n in range(13):
        for widths in product((1,8),repeat=n):
            for scratch in (False,True):
                a=pack(widths,scratch,False); b=pack(widths,scratch,True)
                assert check(widths,scratch,a) and check(widths,scratch,b)
                assert b[2]==align(sum(widths)+8*scratch,16)<=a[2]
                configs+=1; smaller+=b[2]<a[2]; old_total+=a[2]; new_total+=b[2]
                if n>=2:
                    offsets=b[0].copy(); offsets[1]=offsets[0]
                    assert not check(widths,scratch,(offsets,b[1],b[2]));mutants+=1
                if scratch and n:
                    offsets=b[0].copy();offsets[0]=b[1]
                    assert not check(widths,scratch,(offsets,b[1],b[2]));mutants+=1
    max_cases=0
    for wide in range(129):
        widths=(1,)*(128-wide)+(8,)*wide
        for scratch in (False,True):
            b=pack(widths,scratch,True)
            assert check(widths,scratch,b) and b[2]==align(sum(widths)+8*scratch,16) and b[2]<=1040
            max_cases+=1
    # 64 alternating Bool/Int pairs, with scratch: actual old and compact frame sizes.
    example=tuple([1,8]*64)
    print(json.dumps(dict(configurations=configs,smaller=smaller,old_total=old_total,new_total=new_total,overlap_mutants=mutants,max_cases=max_cases,example_old=pack(example,True,False)[2],example_compact=pack(example,True,True)[2]),sort_keys=True))

if __name__=='__main__':run()
