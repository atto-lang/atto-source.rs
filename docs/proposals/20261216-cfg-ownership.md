# CFG ownership

Tracks #2281. Proposed implementation contract, NOT_EXECUTED.

Worklist fixed point over reachable edges; lattice tracks possible ownership states and outstanding loans. Require definite ownership for consumption; joins union possible states, reject ambiguous use; loop backedges converge; exits discharge linear obligations. Test diamonds, loops, unreachable blocks, partial moves, exceptional/cancel exits.

Coordinate https://github.com/atto-lang/atto-spec/pull/883, https://github.com/atto-lang/atto-spec/pull/885 and https://github.com/atto-lang/atto-spec/pull/886 plus earlier #866–869 in atto-spec. Audit existing implementation before changing it. Require executable positive/negative tests and exact-head receipts. No implementation claim.

## Affine/linear CFG refinement

Coordinate the canonical distinction in https://github.com/atto-lang/atto-spec/pull/866 and https://github.com/atto-lang/atto-platform-conformance/pull/2314. Extend the existing ownership pass rather than build a second competing checker; inspect native/Wasm paths and atto-borrow-checker.rs before integration.

1. Infer or obtain a checked resource policy from resolved types (unrestricted, affine, linear); keep it orthogonal to borrow/mutability/Send/effects. Generic aggregate and closure policies are structural. Do not silently downgrade a linear field or type parameter.
2. Analyze per-place initializedness, per-resource obligation identity, owner, move/settlement, live loans and cleanup registration. Track partial moves and enum discriminators; use a finite, conservative abstraction of loop-created resources and correlate discriminated states or reject ambiguous operations. No numeric allocation identity as a proxy for static place identity.
3. Define consume/transfer/drop separately in Ownership MIR. Only affine drop is ordinarily permitted; linear consume must match a typed resolver, an ownership-transferring parameter/return/send, or a verified registered cleanup. No raw drop, implicit conversion or wildcard may erase a linear obligation. Borrowing does not consume.
4. At each join and loop backedge use reachable-edge worklist convergence; validate consumption against all reachable states, not just one predecessor. A failed send retains/returns the original resource. Exiting early, raising, unwinding and cancellation must be analyzed; registration must occur before suspension. Physical retirement requires authenticated completion, not a cancellation flag.
5. Emit one stable semantic diagnostic category per violation (names provisional): duplicate consume, unresolved linear exit, illegal linear discard, live loan, ambiguous join, unauthorized transfer, premature physical retirement. Negative fixtures must parse successfully and fail before executable IR; no generic parser error as evidence.
6. Lower explicit and registered resolution with initializedness/cleanup flags as needed; optimizer must preserve exact observable cleanup and authority identity. Runtime cancellation/actor restart/fault paths require separate refinement, including repeated/stale completion and both scheduler modes. No hidden GC or dynamic execution fallback.

Initial assessment: contract-only; no code path, native/Wasm artifact, CI execution or formal theorem is certified by this amendment. Follow #2281, integrating existing drafts rather than duplicating them.
