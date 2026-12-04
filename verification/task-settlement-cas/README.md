# Atomic task settlement candidate (host only)

Companion to conformance #1083 and the existing delayed wake model. A single
64-bit atomic word packs a nonzero 32-bit generation, 28-bit suspension
sequence and 4-bit phase. A stable slot/actor identity is supplied and checked
by the trusted runtime outside this component. Every successful state update
uses a sequentially consistent compare-exchange. Completion and cancellation
compete for the same word; cancel retains a running pin, release is explicit,
cleanup ownership is claimed once, retirement requires a drained state, and
reuse cannot wrap generation. Suspension sequence exhaustion is fail-closed.

This is a standalone candidate, NOT connected to attoc, the Wasm guest ABI,
or any real scheduler. It controls authority transitions only; payload storage
publication, authenticated opaque execution/cleanup tokens, frame memory,
thread cancellation, multiple cleanup records, actor identity checks and
actual allocation are not implemented. Only the successful execution/cleanup
claimant may perform claimant-only operations. Loom explores the same Rust
code with Loom atomics in four bounded tests; ordinary tests use std atomics.
The crate's pinned direct Loom dependency is optional; hosted resolution and
lock digest are evidence, not a release dependency. No wait-free or WCET claim.

Run `rustc --edition=2021 --test src/lib.rs -o /tmp/task-gate && /tmp/task-gate`
from this directory; `cargo test --features loom` explores interleavings.
