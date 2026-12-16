# Bounded scalar array dispatch reference model

QF_AUFBV, n=0..32, signed 64-bit index, arbitrary 64-bit replacement, arbitrary modeled offset-indexed storage. Explicit 32-way selection matches the bounded i64 equality dispatch design. Seven UNSAT queries: admission equivalence, exact offset, aligned allocation footprint, rejected whole-state preservation, admitted readback, untouched-cell frame, header unchanged. Three SAT controls: actual mutation, truncation alias, negative normalization alias.

Local executed Z3 4.13.3.0: UNSAT x7, SAT x3. SHA256 c270e39644be1618058beed892852c8a9affa16e5b95a450c31ba37a9b78a49c, Git blob 3712db434007e6687b1fe375293da0c72e99929e. Re-run with z3 formal/BoundedScalarArrayDispatch.smt2.

This is a reference model, not a proof of the Rust parser, emitter, byte-level memory implementation, guest unwind or physical allocation. No concurrency, resizing, aliasing, ownership transfer, arbitrary expression evaluation, native AOT or zero-GC proof. The strict unchanged guest corpus must actually execute independently.
