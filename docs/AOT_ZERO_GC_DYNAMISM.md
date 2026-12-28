# RS — controlled dynamism / AOT / zero-GC review policy

Every supported Atto deployment requires **full guest AOT**, including development, tests and debugging. OresVM hosts compiled code and owns scheduling, isolation and lifecycle. It must never interpret Atto source, AST, IR or bytecode. Every reachable path must work with JIT disabled. Reject unsupported programs before executable output.

Only optional optimization of existing AOT code and authorized instrumentation of side effects (such as logging and tracing) may use JIT. Never use it for initial compilation, missing targets or recovery. Sealed builds disable JIT entirely. Preserve application effects and cleanup when probes are disabled, refused or removed. Qualify zero guest tracing GC and process zero GC independently.


**DRAFT / target guidance; not an implementation receipt.** See [organization-wide policy PR #38](https://github.com/ores-truffle-oreslang/.github/pull/38) and [specification PR #18](https://github.com/ores-truffle-oreslang/attolang-language-spec.md/pull/18).

## Compiler review requirements

- Require a full guest AOT baseline. Select sealed execution or governed loading of precompiled modules with versioned ABI, authenticated manifest, capability checks and generation fences. Host-only AOT cannot qualify. Reject runtime source compilation, eval, unknown proxy targets, unbounded reflection and class injection before executable IR.
- Generate virtual method tables, bounded interface/class proxies (separate static facades), generic/macro specializations and closure/async state machines ahead of time. Preserve visibility, type and effect checking, receiver identity, ownership and tree-shake reachability.
- Enforce explicit move/copy/borrow/share, actor heap and task frame ownership, fallible bounded allocation, cycle/long-lived actor reclamation, cancellation/I/O cleanup and generation fences. No closure/function messages or raw pointer actor escapes.
- Preserve language restrictions: no implicit conversions, operator overloading, `%`/`^`/`^^`, or implicit `Option`/`Future` flattening. Legacy/experimental divergence is labeled and rejected in canonical strict profiles; do not claim parity from transpilation success.

## Backend-specific qualification

Rust implementation does not automatically prove AttoLang guest borrow correctness or zero-GC; a Rust host can still use Arc cycles or leak arenas. Prove source-level checks and actual compiled .atto guest execution, distinguish Rust host tests from guest binary evidence, and reject unsupported runtime dynamic constructs before IR.

## Minimum fixture/evidence matrix

| Accept and execute | Reject before IR / stress |
| --- | --- |
| Known-class proxy and finite dispatch table, static facade, typed generics | eval, unknown class, reflection escalation, missing method reachability, runtime injection |
| Owned closure and task continuation, actor Sendable transport | escaped borrow across `await`, closure in channel, shared cycle without lifetime plan |
| Long-lived actor churn and deterministic teardown | quota/OOM, restart/cancellation while I/O active, stale generation, double free |
| Actual emitted target guest artifact and runtime output | host simulation, parser only, missing compiler, hidden runtime fallback, zero-step CI |

For claims of implementation, include exact PR head/tree, fixture blob SHA, compiler and artifact digests, runner/job step logs and memory/GC instrumentation. `steps=[]` or `steps=null` is **NOT_EXECUTED**. This page documents a target; it does not certify current compiler support.
