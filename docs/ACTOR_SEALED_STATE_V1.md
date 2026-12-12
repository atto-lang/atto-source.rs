# Actor sealed state contract — actor-state-lease-v1

Actor fields declared with `let` are actor-owned mutable state. In actor methods
and `receive`, the parser rejects direct `self.field` access. Reads are
by-value projections through `handle_state(critical-read |s| -> s.field)`.
Writes use `handle_state(critical-write |s| -> { self.field = scalar; })`.

The checked write scope is intentionally narrow: pure scalar assignments only.
Calls, nested scopes, return, await, allocation and binder escape are rejected.
A read returns an owned scalar snapshot; it does not return a reference to the
actor's global. The checker independently requires ActorState field mode and
the lexical write-scope bit before lowering a GlobalSet.

This Rust browser runtime executes one actor turn at a time. Consequently
critical-read/write are compile-time authority boundaries within actor-confined
execution, not mutexes and not a claim of concurrent readers inside one actor.
Cross-thread scheduling, reentrancy and native actor synchronization remain
separate runtime contracts.

`verification/actor_state_scope.smt2` exhaustively checks this small finite
admission relation and includes satisfiable negative controls. It does not
prove the Rust implementation or runtime schedule refines the model.
