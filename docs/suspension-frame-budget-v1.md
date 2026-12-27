# Suspension frame budget and effect qualification (draft)

The Rust compiler emits guest artifacts; it is not the JavaScript Wasm host. Complement [Wasm await #50](https://github.com/atto-lang/atto-source.rs/pull/50), [frame lifetime #1205](https://github.com/atto-lang/atto-source.rs/pull/1205) and legacy [Wasm continuation #429](https://github.com/ores-truffle-oreslang/oreslang-source.wasm/pull/429).

Add an opt-in analysis report for each suspending callable: live values at safepoint, frame bytes/alignment, retained ownership and pin class, proven non-escaping frame slots, dynamic allocation sites. Frame fusion or elision is permitted only when cancellation, exception unwinding, borrow lifetime, observation and ordering remain equivalent. Unknown foreign effect remains conservative; reject exclusive borrow escapes as required by current spec. No new syntax. Keep the preoptimization path as differential oracle.

Acceptance: positive source-to-Wasm suspension/resume with returned value; negative escaped mutable borrow before IR; cancellation of nested frames releases once; compare optimized/unoptimized guest result and cleanup trace. Measure emitted artifact bytes, frame bytes per outstanding task and peak linear memory for 1/100/1000 pending tasks. Report compiler/source/host pins separately; compiler-only output is not guest execution. No current support claim.
