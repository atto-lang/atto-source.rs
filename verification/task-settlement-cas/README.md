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

## Slot-bound authority layer

`authority::Slot` hides raw transitions. Execution and cleanup capabilities are non-Copy, non-Clone borrowed references; wake and cancellation tokens are bound to their issuing slot. A failed park returns its execution authority. A lost execution/cleanup token deliberately prevents reclamation rather than fabricating quiescence. A successful completion releases only after caller frame access is finished. Loom checks cross-slot/delayed wake, cancellation, cleanup and relaxed payload observation under SeqCst publication. Slot identity is local Rust reference provenance, not a serialized actor capability; no actual frame payload or scheduler integration. Reuse requires exclusive mutable access. No wait-free or physical allocation guarantee.

## Inline typed cleanup candidate

`InlineCleanup<T,N,C>` stores bounded records and capture fields in inline arrays in caller-owned storage. Admission precedes capture construction, partial construction rolls back in reverse lexical order via a guard, seal stops registration, handler invocation consumes the newest record and failure quarantines remaining work. Typed values may themselves allocate and their destructors must not panic. No physical stack-placement, guest compiler, general recover or scheduler-integration guarantee. The test-only trace vectors allocate; the record module does not. A fatal handler failure deliberately preserves the remaining records until context disposal; retirement authority must not finish on quarantine.

## Managed suspended cleanup candidate

`authority::ManagedContext` owns its gate and inline records together. It does not expose a raw cleanup completion capability. The trusted serial driver chooses initial/resume turns; an active record remains in its own inline slot until the callback completes, and successful drainage automatically consumes the internal claim. A fatal callback error or unwind cannot produce a drained receipt. Initial registration is deliberately limited to before first execution. No serialized wake authentication, real scheduler integration, source lowering, handler PC validation, or physical stack guarantee. The older standalone Slot interface is still a low-level candidate and must not be used as a managed retirement certificate.

## Managed cleanup wake receipts

The managed driver now accepts only an opaque process-local cleanup receipt matching the current pending record (context identity, generation, monotone u32 sequence). Receipt is consumed before handler entry; stale, duplicate and foreign receipts cannot invoke callbacks. Sequence exhaustion quarantines with the active record retained. A nonwrapping process-global AtomicU64 provides unique local context identities; its allocation is not explored by Loom. Receipts are safe-Rust values, not cryptographic or serialized credentials. The trusted serial scheduler must still arrange actual event readiness and handler dispatch. Existing allocation and compiler-boundary probes use the new interface.
