# Scheduler / packed-snapshot refinement contract v1

**Status: abstract composition contract and mutation-sensitive SMT checks. Not a production atomic implementation, guest ABI, or proof that the current Rust scheduler gate refines the Loom implementation.**

## Why direct equivalence is invalid

The Rust scheduler Gate<N> and packed Loom publication model describe different state dimensions:

| Concept | Scheduler gate | Packed snapshot protocol |
|---|---|---|
| Identity | container, actor incarnation, epoch, invocation, continuation, mode | active snapshot generation and slot |
| Lifecycle | queued → granted → running → finished/cancelled; domain may retire | active/inactive slot, reader pin counts, staged/published payload |
| Exclusivity | reader/writer admission and FIFO promotion | one writer publication gate |
| Lifetime | running ticket persists until physical completion | a slot cannot be reused while its pin count is nonzero |
| Retirement | deny new work, revoke queued/granted work, wait for running work | slot pins and publication activity drain before storage reclamation |

**Ticket.epoch is not the packed snapshot generation. Ticket.invocation is not a snapshot generation either.** They solve different ABA/identity problems and must never be substituted for one another.

The packed Loom model is not the production Rust Gate<N> implementation. Its release/acquire atomics protect two-slot immutable snapshot publication. The scheduler gate is currently a bounded sequential state machine with exclusive mutable access. The proof obligation is composition of logical admission and physical storage lifetime, not equality of internal counters.

## Proposed bridge receipt

A trusted scheduler creates a host-owned receipt containing:

(container, actor_incarnation, epoch, invocation, continuation, mode, snapshot_generation, slot)

The logical fields come from a running scheduler ticket. snapshot_generation and slot are captured only after packed-word reader pin acquisition succeeds. Guest code cannot supply or edit this receipt.

### Read operation

1. Start the exact Mode::Read ticket.
2. Authenticate the continuation and obtain the current packed generation/slot.
3. Pin and validate the generation using one CAS protocol on the packed state word. On bounded retry exhaustion, return a retryable result; never read unpinned.
4. Read/copy payload while the pin is held.
5. Release exactly that slot pin with release ordering.
6. Finish only after no further access to pinned storage is possible. A copied scalar may outlive the pin; a slot pointer/reference may not.
7. Finish the scheduler ticket after physical read completion.

### Write operation

1. Start the exact Mode::Write ticket; no implicit read-to-write upgrade.
2. Acquire the single-writer publication gate; competing writers retry/queue without blocking a carrier thread.
3. Stage payload in the inactive slot; reuse is forbidden while that slot has pins.
4. Publish the new generation only after payload staging, with the required release/acquire ordering.
5. Release writer gate only after commit or a safe abort leaving active generation unchanged.
6. Finish the scheduler ticket after publication/abort and all guest access have physically stopped.

### Retirement and cancellation

- Retirement is monotonic: no new admission; queued/granted tickets lose authority and cannot start.
- Cancellation request is not physical completion. Running work must reach its safe completion boundary or the container is quarantined.
- Reclamation requires both scheduler quiescence (retired, no running tickets) and storage quiescence (zero pins, writer gate released, no publication in flight).
- Reused slots/generations do not revive tickets; full ticket identity and snapshot generation are checked in separate domains.

## Abstract proof obligations

The SMT file contains 12 UNSAT safety queries and seven SAT mutation controls. It checks: single-writer exclusion; no reader/writer overlap; no reuse while pinned; payload-before-release publication; retirement revocation; no post-retirement admission; exact-ticket access; access only while running; no reclamation before physical finish or while pinned; and finish-after-unpin/commit.

## Proof boundary

These SMT checks prove only the declared abstract constraints. They do not prove a concrete Rust/C++/JVM/JS implementation refines those constraints, all scheduler interleavings, fairness, lock-freedom or target memory ordering. The existing Loom source is still a research model, not production Rust runtime code.

The next implementation step is a production Rust bridge receipt plus packed atomic storage protocol, with that exact module under Loom. The same trace oracle must exercise both scheduler admission and snapshot storage through the bridge; a second unrelated model must not be called refinement.