# Local binding permissions migration, phase 1

Current-main checker refactor: ordinary Local slots store separate rebinding and direct referent-write flags. The legacy parser/AST continues to map the historical boolean to both flags. Ordinary assignment, suspension assignment, scalar let-shadow checks and index-export mutable metadata continue to use the rebind flag. The direct class field write path uses the separate referent flag; every existing provenance, move, visibility, sealed-state, final-field and live-loan guard is unchanged. Existing explicit borrow! mut compatibility semantics are not altered by this refactor.

This is deliberately NOT source admission for val mut or the strict four-way language profile. The old implementation #102 is under release hold and its checker predates current loan checks; no old carrier evidence is reused. Next: AST source qualifier retention across parser, desugar, generator/lambda and typed lowering; profile-aware owner mutable-loan and receiver permission checks; then independent compiler guest evidence. The local checker flags are not yet a new MIR ABI or proof export. AttoIndex still exposes historical rebinding only. PR #920 overlaps src/check.rs and must be semantically reconciled before either merge.

Tests: two unit truth-table checks and two focused compile-test groups. Not executed during authoring; source-local exact-head CI required.

## Default build, 2027-01-01

A class object held by `val`, `val mut` or `const mut` may now change in the default build, as in the local bindings v2 table of atto-spec chapter 27. A `const` object may not: it refuses direct writes, writing methods, `borrow! mut` and a `mut` parameter. Plain `let` still may change its object here. Only the `local-owner-permissions` feature makes it read-only, because existing programs depend on it.

Methods declared outside their class carry the receiver as written: `(mut self: X)` and `(mut X self)` may write, `(self: X)` and `(X self)` promise not to, and `(X)` and `(X _)` leave it to the body. `tests/field_receivers.rs` checks this.
