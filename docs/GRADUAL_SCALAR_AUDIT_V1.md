# Gradual scalar verification audit (experimental)

Run the native CLI with:

```sh
attoc --verify-audit-scalar-v1 input.atto logical/input.atto selected_callable
```

This pilot compiles using the existing checked guest capture, and projects the same typed scalar SSA as `--index-cfg-v1`. The report contains the selected resolved callable, actual CFG operation/operand IDs, exact source/CFG/guest SHA-256 and conservative path-local interval classifications for +, -, *, negation and division. The compiler produces no guest file through this diagnostic command. The library returns the unchanged guest bytes for comparison. No runtime check is removed and no strict admission is implemented; do not interpret `model_safe` or a digest as authenticated proof of source or machine-code correctness.

The arithmetic engine is the byte-identical, pinned public [shared reference](https://github.com/atto-lang/atto-common-source/blob/0136147a1b1b860eaae552cc622a8b65240f835f/formal/checked-i64-guards/gradual_interval.rs), Git blob `1aaf238ffbec7f25bfecf0fc3ab4c37f2cdbcb2c`. Its source-owned [CI run](https://github.com/atto-lang/atto-common-source/actions/runs/46492813778) executed 21 tests each in debug and optimized configurations. This is host-reference evidence only; compiler integration must execute separately.

The bounded whole-unit CFG projection must be available; unrelated code outside this closed scalar profile can make the audit unavailable without changing ordinary compilation. A selected function with calls, loops, phi nodes, unknown control flow or contradictions yields unsupported or an admission diagnostic rather than selective proof claims. Scalar facts are immutable; branches are separate. Unknown arithmetic uses full-width normal-continuation intervals, retaining original checks. This is not a claim about handled errors, memory, actor effects, resource limits, liveness or general project verification. The existing `--verify=strict` quantity profile is unchanged.

Coordination: [canonical spec #424](https://github.com/atto-lang/atto-spec/pull/424), [shared interval #193](https://github.com/atto-lang/atto-common-source/pull/193), [AttoIndex SSA #59](https://github.com/atto-lang/atto-index.rs/pull/59) / [#64](https://github.com/atto-lang/atto-index.rs/pull/64), [LLVM division #955](https://github.com/atto-lang/atto-source.llvm/pull/955), [Java strict scalar #1943](https://github.com/atto-lang/atto-source.java/pull/1943). No parallel proof IR or new source grammar.

Validation: exact-head CI checks the shared blob, executes reference tests, malformed adapter tests, real compiler audit integration in debug and release, JSON identity/coverage checks and a compiled Wasm guest. Until those steps run, report this integration as NOT_EXECUTED, not verified. Next: independent CFG/source evidence validation, shared source fixture parity, incremental identity and explicit selected-property strict requirements.

## First execution and corrected admission fixture

[Run 46494570478](https://github.com/atto-lang/atto-source.rs/actions/runs/46494570478), head 875eb90671f4e40ebcb1c0070246ce136d66ae60: 21/21 shared reference and 3/3 adapter unit tests passed; integration 2/4 passed, 2 failed at the ordinary checked compiler admission boundary (E_UNSUPPORTED, dynamic division requires proven nonzero and no MIN/-1 or typed ordinary-error lowering). Release and actual CLI/guest steps did not execute. The corrected positive fixture uses branch-sensitive subtraction, retaining both a model-safe and an unknown operation. The original division fixture remains a negative regression asserting identical ordinary and audit diagnostics. This does not add dynamic division lowering or weaken admission. New exact-head evidence required.

## Profiling-specific proof boundary

The guard from Rust profiling #531 supplies a concrete refinement use case. Two synthetic typed-CFG adapter tests exercise positive and negative branch paths, guard facts tied to the exact SSA divisor, and the relational gap between proving division safe and proving its quotient times the same divisor safe. The pinned interval engine intentionally returns a full-width quotient range, so the product remains unknown even on the admitted path. No result authorizes unchecked lowering; the original compiled dynamic-division rejection stays mandatory. The new tests are authored, not executed at this head. Do not confuse the prior successful dedicated audit workflow 46536618537 with a pass on this change.

## Ordered subtraction through the compiler

The audit now pins [the shared verifier revision](https://github.com/atto-lang/atto-common-source/blob/641b7859729ad107b077e3586575c74cf3cd5278/formal/checked-i64-guards/gradual_interval.rs), Git blob `aa50655278011a13aaaaed669ced494dc23e0a22`. This replaces the original pin above. Ordering facts come from the compiler-owned comparison and its selected CFG edge. With `b >= 0` and `a >= b`, the audit reports `a - b` as a model-safe candidate and carries a nonnegative result range on normal continuation. The same subtraction on the sibling path remains unknown. The integration test compiles both `a >= b` and `b <= a`, checks byte identity with ordinary emission, and executes Wasm for a successful result and a signed-underflow trap on the sibling branch.
