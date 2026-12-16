# CBC01–CBC20: Rust compiler, native compiler host and Wasm guest lowering implementation work plan
DRAFT / NOT_EXECUTED. Coordinator: [atto-spec #631](https://github.com/atto-lang/atto-spec/pull/631). This is a backend integration work package, not a duplicate language spec or implementation. No grammar or backend support is certified.

## Existing implementation reconciliation
Reconcile #516 (src/ast.rs, src/parser.rs, src/check.rs, src/wasm.rs, tests/design_contracts_static_aot.rs and tests/design_contracts_guest.mjs) and #1180 (src/parser.rs, src/lib.rs, existing scalar/index/loan tests). #516 dynamic contract guards are runtime evidence, not static proof. Do not overwrite the integration stack or introduce competing syntax.
Legacy overlap candidate: https://github.com/ores-truffle-oreslang/oreslang-source.rs/pull/38. Initial title/path triage only; inspect exact diffs and related open work before integrating. No supersession or closure asserted.

## First executable vertical slice
CBC01–02: add bounded refinement and static caller VC admission to existing contract path. CBC06/07/10: solver-independent typed VC results and counterexamples; distinguish static proof from dynamic guard. CBC14: bind proof invalidation to semantic fingerprints. CBC19: same checked subtraction and negative controls, execute supported emitted guests.
Target: checked integer balance >= amount >= 0, result = balance - amount within machine range. Positive proof and execution, negative missing precondition, invalid result, overflow edge, timeout/unknown, and deliberate wrong-lowering controls. No new source syntax until canonical grammar is agreed. A parser failure is not a semantic negative.

## All twenty initiatives
| ID | Area | Backend obligation | Status |
|---|---|---|---|
| CBC01 | Refinement checking | bounded checked scalar aliases; implication and range proofs; unknown requires explicit checked boundary | NOT_EXECUTED |
| CBC02 | Contracts | pure pre/postconditions and old snapshots; caller obligation, no silent runtime fallback | NOT_EXECUTED |
| CBC03 | Effects | transitive inferred effect row, indirect calls, suspension and allocation | NOT_EXECUTED |
| CBC04 | Typestate | affine transitions, failed operations preserve ownership and cleanup | NOT_EXECUTED |
| CBC05 | Resource budgets | strict no allocation / no blocking profile, explicit stack assumptions | NOT_EXECUTED |
| CBC06 | Verification | typed VC, pinned theory and assumptions, verified result or explicit unknown | NOT_EXECUTED |
| CBC07 | Contract quality | satisfiability, mutation controls, no vacuous success | NOT_EXECUTED |
| CBC08 | Synthesis | candidate import only; unchanged contract validation, reject unresolved hole | NOT_EXECUTED |
| CBC09 | Proof packages | validate certificate against contract, toolchain, dependencies and artifact | NOT_EXECUTED |
| CBC10 | Repair | stable obligation IDs and counterexample, refuse contract weakening | NOT_EXECUTED |
| CBC11 | Semantic index | publish stable symbol, effect and obligation relations to AttoIndex | NOT_EXECUTED |
| CBC12 | Typed edits | validate revision-bound typed AST transactions; round-trip and atomic rejection | NOT_EXECUTED |
| CBC13 | Canonical AST | normalize approved aliases only; retain evaluation order | NOT_EXECUTED |
| CBC14 | Incremental proof | dependency fingerprints, reverse invalidation, cache never elevates unknown | NOT_EXECUTED |
| CBC15 | Semantic merge | emit contract/effect/ABI diff for atto-integration.rs; reverify merge candidate | NOT_EXECUTED |
| CBC16 | Actor protocols | mailbox capacity, affine permits, cancellation and stale generation controls | NOT_EXECUTED |
| CBC17 | Workflows | bounded crash/retry and compensation semantics; external effects explicitly scoped | NOT_EXECUTED |
| CBC18 | Verified library | reuse shared library contracts; checked numeric/resource/channel guest controls | NOT_EXECUTED |
| CBC19 | Parity | same source bytes and normalized traps, exact target and independently qualified AOT/GC | NOT_EXECUTED |
| CBC20 | Agent benchmark | pinned compiler interface, held-out test execution and equal-budget measurements | NOT_EXECUTED |

## Backend qualification
Test native and Wasm guest profiles separately wherever supported; compiler running natively is not native guest execution. Validate produced Wasm, imports, traps, and actual executed guest outcome. Fail closed on unsupported verified mode; no unapproved source mirroring.
Evidence must pin source blob, exact compiler head/tree, target, toolchain, artifact, run URL and nonzero material steps. Separate proof, bounded exploration, runtime enforcement, tests, unsupported and unknown. Never use host models or registry integrity as guest proof. Preserve ownership, actor isolation, sealed AOT, and zero guest GC claims independently. No cross-org export without independent destination authorization.

## Draft exit checklist
- [ ] Reconcile overlapping changes and canonical spec decisions.
- [ ] Pin conformance fixtures; validate positive and intended negative controls.
- [ ] Integrate parser/type checker/VC/lowering in production paths, with failure atomicity.
- [ ] Run material exact-head tests and record receipts; reject unknown in strict verified profile.
- [ ] Report supported subset, limitations and remaining CBC work by ID.
