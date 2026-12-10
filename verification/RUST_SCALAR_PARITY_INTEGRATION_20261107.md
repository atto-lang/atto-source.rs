# Integrated Rust scalar parity, source-owned — 2026-11-07

Status: **NOT_EXECUTED / NOT_CERTIFIED**; do not merge or release based on this document or a conflict-only mergeable state.

Base main `e516b09622f6d1b9d61330aff88e6c86bb6d97f1` tree `1768fc4599596ea09d16cb39620b1c8d345f91f2`. Pinned source PR heads:
- #25 `6260ef9311adda5f352d6138f3b534667f77fac2`: source-owned exact checkout gate and hostile worktree regression tests
- #28 `29398535fe99679cfc85f948b9c50f6b70c36c5c`: scalar immutability and canonical `.atto` fixture
- #29 `4c7fcbbe19aee66a719678260b9cad9f248d3b0f`: line/comment scanner and full-width signed-i64 guest fixtures
- #30 `8cebadc6e8c609efc2bc826580d0ba649827fd7e`: private symbol isolation and native ABI probes
- #31 `0de639870b245bfc8b9dbe9706f83c9629e70ab6`: 17 LLVM-sourced portable scalar guest programs

All unconflicted files are included by their **unaltered Git blob IDs**. The only semantic merges are `src/frontend.rs`, `tests/native_object_execution.rs`, and `tests/CONFORMANCE.md`. The source export authorization remains disabled; no external carrier is approved by this integration.

Required independent exact-head gates:
1. Verify expected source commit SHA, exact tree, index/worktree cleanliness, all source blob provenance, and no external source export.
2. Run source-owned `verification/ci-worktree-v1/verify.sh` with `EXPECTED_HEAD`, then `verification/ci-worktree-v1/test.sh`, and re-verify original head.
3. Run `cargo fmt --all -- --check`; `cargo test --locked --all-targets`; `cargo clippy --locked --all-targets -- -D warnings`.
4. Require **executed** Cranelift ELF guest tests, 17 LLVM scalar source fixtures, packed ticket/receipt, full-width signed-i64 C oracle, private linker visibility, and normalized semantic diagnostics. Obtain independently verified Java and LLVM guest receipts.
5. Obtain independent PR review and enforce required main protection before merging. A workflow with zero executed steps is missing evidence, not a passing test.

No claim of checked-overflow, actors, per-actor heaps/stacks, ownership, async/select or hard-RT parity. Overflow/division are out of scope of the shared portable-i64 contract.

## Historical conformance snapshot (retained during current-main reconciliation)

The following is the donor document at 2dc9b8633ed6b79b78561a7b1e1ea1ca8308fa89, blob 9d0afe18872f2d7c1b073354c464604650ecfe35, retained verbatim as historical context rather than a statement of the current compiler's implementation or test coverage. Current main 520acbd9d17067456a1cba768f4de6531f94b63b has reorganized the live conformance documentation and removed at least one historical test path. Restore the live document to its exact mainline blob; do not resurrect deleted tests or substitute historical CI for current-head evidence. The intended sequential scalar rebinding, exact-width arithmetic, source-owned qualification and independent backend receipts remain reconciliation requirements. This is a scoped documentation resolution only; other divergent paths and the full branch merge remain outstanding.

---

# Canonical scalar conformance v1

These fixtures were copied from \`ores-truffle-oreslang/oreslang-source.java\` (\`main\` commit \`2804333264e4bbfcc9015d02b63b3caf11a3ada1\`), sourced from \`contracts/v1/semantics/fixtures\`, plus \`contracts/v1/fixtures/nested-comments.ores\`. LLVM carries the same shared contract.

Implemented Rust fixture subset:
- **Native:** add, precedence, forward, underscores, unary, owned-identifier, nested-comments.
- **Diagnostic classes:** unknown_name, call_arity, duplicate_declaration, integer_overflow, unterminated_comment.
- **Pending:** general borrow/ownership violation, try/finally, defer, actors, Task continuations, async, non-scalar types, runtime ABI parity, overflow arithmetic semantics beyond the portable no-overflow subset.

The \`tests/conformance.rs\` tests require compilation of all positive inputs, and exact classification of negative inputs. The GitHub workflow executes the positive cases through a real host linker and program, checking exit codes. No JSON-contract checker alone is treated as native execution evidence.

## Rust native i64 parity extension (November 2026)

`tests/source_i64_parity.rs` covers the seven expressions in the Java/LLVM
`contracts/v1/source-i64/portable-i64.v1.json` (shared Git blob
`bbc319c19ecd007109d33592e210091eb267e5a2`), plus two extra exactness
cases around 2^53. Each case compiles real Oreslang source to a Cranelift
object, links with a C oracle, *executes* the native guest, and compares the
full signed `int64_t` result. The C driver avoids the 8-bit exit-code
truncation of earlier scalar tests.

`tests/fixtures/proxy-packed-receipt.ores` is byte-identical to the existing
Java/LLVM shared guest fixture (Git blob
`13925491ac224bc5108097e73927968120eb182d`). The Linux integration
test compiles, links and executes the complete packed ticket/receipt program
and requires exit 42; this exercises exact `i64` arithmetic above 2^53.

The lexical regression tests ensure block delimiters inside `//` comments
do not alter source admission or the emitted effect contract; `//` ends at
LF or CR. A real unterminated block comment still fails with its exact source
offset.

**Evidence boundary:** these tests are executable acceptance gates, not proof
that a particular GitHub exact-head run has passed. Rust's checks do not
certify execution on Java/LLVM, source-level actor tickets, general ABI
parity, checked arithmetic overflow, division, or broader language/runtime
parity. The Java/LLVM portable-i64 contract is explicitly marked
`reference-only-not-compiled-execution`; backend execution receipts must
be independently verified before changing that status.

## Native symbol visibility: Rust-only executable parity gate

Canonical new source: `tests/fixtures/private-linkage.atto`, using `pub fnc answer`
and a non-public `fnc bump` helper. `src/codegen.rs` now emits `Linkage::Export`
for public functions and the executable entry `main`, and `Linkage::Local` for
other private functions. This preserves internal calls while preventing a
private symbol from becoming a public C/native linker API.

The Linux `native_object_execution` integration test checks the emitted ELF
global symbol table, links and executes an external C caller of `answer` (exit
42), and requires external linking against `bump` to fail. A separate
`profile_cli` test repeats public/native execution and symbol isolation with
`--strict-aot`. An implicit non-`pub` `main` still links, matching the existing
entry-point convention and release tree-shaker root.

**Evidence boundary:** these are Rust/Cranelift compiler-backed native guest
tests, not Java/LLVM execution receipts. Until this PR's exact-head CI runs
and the actual linker tests pass, record them as **NOT_EXECUTED**. Actor
ownership, isolation, capability and runtime parity remain **NOT_CERTIFIED**.

## Immutable and explicit mutable scalar parity (source-to-native gates)

`tests/immutable_binding_parity.rs` from Rust PR #27 covers canonical immutable spellings, duplicate/forward/unknown names, malformed literals, lexer adversarial cases, and paired effect-IR equivalence. `tests/fixtures/immutable-bindings.atto` compiles to a real native executable in CI (expected exit 42). This integration retains the latest Rust PR #28's `define fnc` parser support, explicit mutable `let`/`mut` scalar initialization/rebinding (`=`, `+=`, `-=`), ordered capture-resistant SSA-style versions, and full signed-i64 C ABI native guest probes. This is **only sequential scalar rebinding**, not branch-merged SSA/phi support, nominal referent mutation or ownership parity.

**Gate:** This branch combines Rust PRs #27–#31. Their separate source-only evidence does not certify this combined tree. All Cargo format/test/Clippy, native full-i64, ELF visibility and exact-source steps must run on this exact integration head. Failed runs with `steps=null` are runner-admission failures, not failed tests. Java/LLVM guest parity requires independent exact-head receipts.

## Integrated source-owned CI checkout policy

The PR #33 verification scripts `verification/ci-worktree-v1/verify.sh` and `test.sh` reject physical checkout shadows and run negative mutations before compiler tests; CI invokes and rechecks them on the exact PR head. The `immutable-bindings.atto` source-to-native exit-42 CI step from PR #32 is kept after Cargo tests. A workflow with `steps=null` is runner admission, not a test result.
