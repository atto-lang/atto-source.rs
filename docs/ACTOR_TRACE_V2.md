# Actor-trace v2 reference parity (Rust)

Pinned public contract from [atto-common-source @ 8762086](https://github.com/atto-lang/atto-common-source/commit/8762086667c48d437b8e695cf4cc0effebada78d); canonical contract blob `732cf613c10a49bc75280f31ecfe6559614d4702` matches Java and LLVM.

Run the isolated reference tool:

```sh
cargo run --locked --manifest-path tools/actor-trace-v2/Cargo.toml -- --require-backend reference --require-subject reference_model TRACE.json
```

The checker accepts space-separated producer requirements, parallel-receiver/read/cross-actor witness requirements, minimum admission and CONTROL counts, and one or more receipt paths. Unknown or repeated options fail closed. It is not a byte-for-byte clone of the legacy argument parser (abbreviations and option=value syntax are not supported).

The contract workflow executes the evidence classification model, typed lifecycle/concurrency model, and JSON wire refinement in debug and optimized profiles. Reference contract parity only: no compiler/runtime producer changes or native execution qualification. Backend eligibility does not prove receipt production. Reconstructed observations remain diagnostic-only. See [shared evidence policy](../contracts/ACTOR_TRACE_EVIDENCE.md).
