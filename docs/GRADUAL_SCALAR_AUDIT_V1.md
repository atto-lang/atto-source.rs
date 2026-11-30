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
