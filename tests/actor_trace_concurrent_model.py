"""Finite interval-order differential for concurrent receivers and retirement."""
from itertools import permutations
import json
from actor_trace_lifecycle_model import checker, receipt

CONTRACT = json.loads(checker.CONTRACT.read_text())

def e(kind, actor="a", gen=1, **kw):
    return dict(kind=kind, actor_id=actor, generation=gen, **kw)

def spawn(actor="a", gen=1, serial=False):
    return e("actor_spawn", actor, gen, serial=serial)

def send(n, actor="a"):
    return e("send_accept", actor, message_id=f"m{n}")

def turn(kind, n, actor="a"):
    return e(kind, actor, message_id=f"m{n}", receiver_id=f"r{n}")

def lock(kind, n, mode):
    return e(f"critical_{mode}_{kind}", receiver_id=f"r{n}")

def compare(label, prefix, middle, suffix, oracle):
    valid = count = 0
    for order in permutations(middle):
        positions = {name: i for i, (name, _) in enumerate(order)}
        expected = oracle(positions)
        rows = prefix + [row for _, row in order] + suffix
        try:
            actual = checker.verify_trace(receipt(rows), CONTRACT)
        except checker.TraceViolation:
            actual = None
        if (expected is None) != (actual is None):
            raise RuntimeError(f"{label}: decision disagreement {positions}")
        if expected is not None:
            if any(actual[key] != value for key, value in expected.items()):
                raise RuntimeError(f"{label}: witness disagreement {positions}")
            valid += 1
        count += 1
    if not 0 < valid < count:
        raise RuntimeError(f"{label}: vacuous domain")
    print(label, count, valid)
    return count, valid

def overlap(p, a,b,c,d):
    return p[a] < p[d] and p[c] < p[b]

def counts(parallel=False, reads=False, cross=False):
    return dict(admitted=2, completed=2, discarded=0,
                parallel_receives_witnessed=parallel,
                parallel_reads_witnessed=reads,
                cross_actor_overlap_witnessed=cross)

def run():
    results = []
    middle = [(f"{prefix}{n}", func(n)) for n in (1,2) for prefix,func in [
        ("s",send),("b",lambda n:turn("receive_start",n)),
        ("f",lambda n:turn("receive_complete",n))]]+[("close",e("actor_close"))]
    for serial in (True,False):
        def delivery(p):
            if not all(p[f"s{n}"] < p[f"b{n}"] < p[f"f{n}"] and
                       p[f"s{n}"] < p["close"] for n in (1,2)):
                return None
            if (p["s1"] < p["s2"]) != (p["b1"] < p["b2"]):
                return None
            par = overlap(p,"b1","f1","b2","f2")
            if serial and par:
                return None
            return counts(parallel=par)
        results.append(compare(f"serial={serial}",[spawn(serial=serial)],middle,
                               [e("actor_retire")],delivery))
    for m1,m2 in [("read","read"),("read","write"),("write","write")]:
        prefix=[spawn(),send(1),send(2),turn("receive_start",1),turn("receive_start",2)]
        middle=[(f"{k}{n}",lock(kind,n,mode)) for n,mode in [(1,m1),(2,m2)]
                for k,kind in [("l","enter"),("u","exit")]]
        middle += [(f"f{n}",turn("receive_complete",n)) for n in (1,2)]
        def locks(p):
            if not all(p[f"l{n}"] < p[f"u{n}"] < p[f"f{n}"] for n in (1,2)):
                return None
            intersects=overlap(p,"l1","u1","l2","u2")
            if intersects and (m1=="write" or m2=="write"):
                return None
            return counts(parallel=True,reads=intersects)
        results.append(compare(m1+"-"+m2,prefix,middle,
                               [e("actor_close"),e("actor_retire")],locks))
    prefix=[spawn("a",serial=True),spawn("b",serial=True),send(1,"a"),send(2,"b")]
    middle=[("b1",turn("receive_start",1,"a")),("f1",turn("receive_complete",1,"a")),
            ("b2",turn("receive_start",2,"b")),("f2",turn("receive_complete",2,"b")),
            ("c1",e("actor_close","a")),("c2",e("actor_close","b"))]
    def separate(p):
        if not all(p[f"b{n}"]<p[f"f{n}"] for n in (1,2)):
            return None
        return counts(cross=overlap(p,"b1","f1","b2","f2"))
    results.append(compare("cross-actor",prefix,middle,
                           [e("actor_retire","a"),e("actor_retire","b")],separate))
    # All five remaining lifecycle transitions of two generations.
    middle=[("c1",e("actor_close")),("r1",e("actor_retire")),
            ("s2",spawn(gen=2)),("c2",e("actor_close",gen=2)),
            ("r2",e("actor_retire",gen=2))]
    def generations(p):
        if not p["c1"]<p["r1"]<p["s2"]<p["c2"]<p["r2"]:
            return None
        return dict(spawns=2,admitted=0,completed=0,discarded=0)
    results.append(compare("restart",[spawn()],middle,[],generations))
    good=[spawn(),send(1),turn("receive_start",1),turn("receive_complete",1),
          e("actor_close"),e("actor_retire"),spawn(gen=2),
          e("actor_close",gen=2),e("actor_retire",gen=2)]
    bad=[
        good[:6]+[spawn(gen=3)]+good[7:],
        good[:7]+[e("actor_close")]+good[7:],
        good[:6]+[e("actor_retire")]+good[6:],
        good[:7]+[e("send_accept",gen=2,message_id="m1")]+good[7:],
        [spawn(),send(1),e("actor_close"),e("actor_retire")],
        [spawn(),e("control_admit"),e("actor_close"),e("actor_retire")],
    ]
    checker.verify_trace(receipt(good),CONTRACT)
    for rows in bad:
        try:
            checker.verify_trace(receipt(rows),CONTRACT)
        except checker.TraceViolation:
            continue
        raise RuntimeError("negative retirement witness accepted")
    total=sum(n for n,_ in results)
    if total!=13080:
        raise RuntimeError(f"wrong domain {total}")
    print("ACTOR_TRACE_CONCURRENT_REFERENCE_PASS",total,sum(n for _,n in results),len(bad))

if __name__=="__main__":
    run()
