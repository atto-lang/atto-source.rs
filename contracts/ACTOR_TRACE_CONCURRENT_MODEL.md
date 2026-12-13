# Concurrent receiver and retirement reference

This test exercises the existing canonical actor-trace checker against independent interval-order predicates. It enumerates two-message serial and parallel delivery permutations, read/read, read/write and write/write intervals, distinct-actor overlap and two-generation retirement ordering. It compares both admission decisions and observed overlap/count witnesses, and rejects six explicit invalid retirement histories. Fixed prefixes/suffixes bound the domain: 13,080 permutations per execution; no unbounded proof or physical quiescence claim. It does not execute native guest code.

Run `python3 tests/actor_trace_concurrent_model.py` and `python3 -O tests/actor_trace_concurrent_model.py`.
