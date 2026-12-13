# Bounded e-graph and equality-saturation reference v1

Status: host-only reference, not a compiler optimizer, extraction policy, proof of program equivalence or backend integration.

## Purpose

Atto has nine compiler backends and several independent scalar optimizers. Before any of them adopts equality saturation, the shared semantics need a bounded reference for what an e-graph is allowed to assume about checked Atto scalar expressions.

This slice adds `src/egraph_reference.rs`: a hash-consed e-graph with union-find, congruence closure, restricted rewrites and cheapest-expression extraction over pure `i64` arithmetic.

## Expression model

E-nodes are limited to:

- `Num(i64)`
- `Neg(edge)`
- `Add(left, right)`
- `Mul(left, right)`

Evaluation uses checked signed 64-bit arithmetic. `Expr::eval` returns `None` on overflow, matching the admitted scalar trap profile.

## Rewrites

Only identities that preserve checked results for every input are applied:

| Rule | Why it is admitted |
| --- | --- |
| `x + 0 -> x`, `0 + x -> x` | Adding zero cannot introduce or remove an overflow |
| `x * 1 -> x`, `1 * x -> x` | Multiplying by one cannot introduce or remove an overflow |
| `x * 0 -> 0`, `0 * x -> 0` | Multiplication by zero cannot overflow |
| `x + y <-> y + x` | Checked addition is commutative |
| `x * y <-> y * x` | Checked multiplication is commutative |
| `-(-x) -> x` | Double negation is exact except where the inner negation already traps |

Associativity, distributivity, `x - x -> 0`, and reassociation of overflow-sensitive operations are deliberately excluded. Regrouping checked integer arithmetic is not generally sound. Unions supplied directly by a caller are asserted equalities; this module does not prove them sound for effects, trapping operand evaluation or language constructs outside the node set.

## Bounds

- At most 512 e-nodes.
- At most 64 saturation iterations.
- At most 10,000 unions per graph.
- Extraction depth at most 128.
- Extraction uses positive costs with saturating arithmetic, so a selected child is strictly cheaper than its parent and reconstruction cannot cycle.

Budget exhaustion returns an error; no partial result is labeled saturated or extracted.

## Evidence

Local macOS arm64, rustc 1.98.0:

- `cargo test --release --locked --lib egraph_reference`: 7 passed, 0 failed.
- Full `cargo test --release --locked`: 526 passed, 1 failed, 2 ignored. The single failure is the pre-existing `filesystem_package_resolver_injects_builtin_without_disk_shadow` macOS case, which rejects the symbolic-linked system temporary directory; the same test fails on unmodified `main` at `c92156b73`.
- No `egraph_reference.rs` diagnostics were emitted by `cargo check` or `cargo clippy`. Repository-wide clippy under rustc 1.98.0 reports pre-existing warnings in unrelated modules.

The tests cover hash-consing, congruence after union, identity extraction, double negation, a cyclic union with a finite base, idempotent saturation, 200 randomized depth-4 expressions with checked evaluation comparison, node-budget failure and invalid IDs.

These are host unit-reference results. No parser, typed IR, effect model, backend lowering, Wasm guest execution, benchmark or exact-head CI qualification is claimed.

## Intended integration

1. Extend nodes only after the typed scalar IR and effect/trap evaluation order are fixed.
2. Treat caller unions as proof obligations, not optimizer facts.
3. Add per-backend cost models without changing semantic admissibility.
4. Require translation validation or independently checked extraction before any backend uses extracted terms.
5. Keep saturation behind explicit budgets and an opt-in compiler phase.
