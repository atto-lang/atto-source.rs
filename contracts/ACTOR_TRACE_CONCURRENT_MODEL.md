# Concurrent receiver and retirement reference

The Rust typed checker and its JSON adapter are tested against independent interval-order predicates. The domain includes two-message serial and parallel delivery, read/read, read/write and write/write intervals, distinct-actor overlap, and two-generation retirement ordering. Tests compare admission decisions and overlap/count witnesses and reject six explicit invalid histories.

Run `cargo test --locked --manifest-path tools/actor-trace-v2/Cargo.toml -- --nocapture` and the same command with `--release`. The bounded domain contains 13,080 permutations per invocation. The test does not execute native guest code or prove physical quiescence or unbounded correctness.
