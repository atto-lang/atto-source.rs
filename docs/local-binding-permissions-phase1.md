# Local binding permissions migration, phase 1

Current-main checker refactor: ordinary Local slots store separate rebinding and direct referent-write flags. The legacy parser/AST continues to map the historical boolean to both flags. Ordinary assignment, suspension assignment, scalar let-shadow checks and index-export mutable metadata continue to use the rebind flag. The direct class field write path uses the separate referent flag; every existing provenance, move, visibility, sealed-state, final-field and live-loan guard is unchanged. Existing explicit borrow! mut compatibility semantics are not altered by this refactor.

This is deliberately NOT source admission for val mut or the strict four-way language profile. The old implementation #102 is under release hold and its checker predates current loan checks; no old carrier evidence is reused. Next: AST source qualifier retention across parser, desugar, generator/lambda and typed lowering; profile-aware owner mutable-loan and receiver permission checks; then independent compiler guest evidence. The local checker flags are not yet a new MIR ABI or proof export. AttoIndex still exposes historical rebinding only. PR #920 overlaps src/check.rs and must be semantically reconciled before either merge.

Tests: two unit truth-table checks and two focused compile-test groups. Not executed during authoring; source-local exact-head CI required.

## The rule since 2027-01-02

The checker now follows the local bindings v2 table of atto-spec chapter 27:

| Declaration | The name can be set again | Its object may change |
| --- | --- | --- |
| `const`, `@`, type-first | No | No |
| `let` | Yes | No |
| `val`, `const mut`, `val mut` | No | Yes |
| `let mut` | Yes | Yes |

Changing an object means writing a field or an element, calling a method that changes it, lending it with `borrow! mut`, or passing it with `borrow!` to a `mut` parameter. A read-only declaration refuses each of these with `E_IMMUTABLE`, and the message says what to write instead. Numbers, booleans and strings have nothing inside to change, so `set x <- 2;` works for a plain `let`.

Until this date a plain `let` could change its object, and the `local-owner-permissions` option turned the rule on. The option is gone.

Methods declared outside their class carry the receiver as written: `(mut self: X)` and `(mut X self)` may write, `(self: X)` and `(X self)` promise not to, and `(X)` and `(X _)` leave it to the body. `tests/field_receivers.rs` checks this.
