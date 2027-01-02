# Scalar actor startup in Wasm

Declare up to 256 integer inputs per actor and consume them once in
`on_start`. Typed actor definitions can have different schemas. The module
uses a common operand width and pads shorter calls with zero. The 256 limit
is private to generated startup calls. Ordinary functions keep their limits.

The trusted loader creates a separate instance for each child. A supervised
host saves the value of the mutable i64 export `atto_checkpoint_v1_<kind>`
after a successful turn. It replays startup in a fresh instance and restores
that saved value before queued DATA resumes. A failed turn must discard
tentative children, mail and output. Guests cannot use this host export as a
source-language field.

Run `cargo test --locked --test actor_init` with Node.js on PATH. The pinned
platform conformance suite runs the same artifact through both Wasm hosts.
