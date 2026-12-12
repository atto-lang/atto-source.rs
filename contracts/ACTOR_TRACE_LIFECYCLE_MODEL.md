# Actor trace lifecycle finite differential model

The previous shared validator (historical Git blob `02a42b5781947b87af0ee868aab177031d48d41a`) has been replaced in this Rust repository by the typed checker and JSON adapter. The canonical contract bytes remain unchanged.

The independent partial-order oracle enumerates every permutation of three finite histories: ordinary delivery, CONTROL fencing and discard, and a write-locked receive. Both the typed checker and the JSON encode/decode path are compared against the oracle. Six explicit negative witnesses cover stale generation, wrong message, duplicate settlement, CONTROL priority, lock release, and retirement.

Run `cargo test --locked --manifest-path tools/actor-trace-v2/Cargo.toml -- --nocapture` and the same command with `--release`. The lifecycle domain contains 46,080 permutations per invocation. These bounded observed-history tests are not a proof of runtime instrumentation completeness, physical quiescence, or native actor correctness.
