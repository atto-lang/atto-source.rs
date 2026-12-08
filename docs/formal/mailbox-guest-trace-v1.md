# Compiled guest mailbox trace refinement — browser Wasm reference

Status: **compiler artifact and guest execution required; workflow result is the evidence, not this document.**

The preexisting `tests/conformance.mjs` compiles `.atto` fixtures using the actual
browser-Wasm compiler, instantiates the resulting Wasm guests and calls
`actor_receive`. This PR adds an optional event sink at those guest/host
boundaries and validates every positive fixture's mailbox history with the
independent `tests/actor-trace-refinement.mjs` oracle.

### Events

```text
actor_spawn(actor_id, generation)
send_accept(actor_id, generation, message_id)
receive_start(actor_id, generation, message_id)
receive_complete(actor_id, generation, message_id)
actor_close(actor_id, generation)
```

IDs are allocated monotonically in a single `runGuest` instance. The
browser reference guest host has generation 1 and executes its actor mailboxes
serially after main returns. This is a **legitimate scheduling subset**, not
the concurrent actor contract. Each accepted message must start receive in
per-actor FIFO order, complete exactly once, and be fully accounted for when
its actor is closed. For these successful fixtures no accepted delivery can
silently disappear or be double-settled.

The oracle rejects unknown actor IDs, stale generations, forged actions,
duplicate admission, nonconsecutive message IDs, wrong FIFO identity, phantom
dispatch, wrong/double settlement, close-before-drain, post-close sends,
missing terminal events, unadmitted messages, unexpected trace fields,
capacity overflow, late spawns and scheduling histories impossible for this
serial browser host. Its resource limits are shared with the test host. At least one actor and two successful
deliveries must actually execute, preventing vacuous green fixtures.

### Commands

```sh
node --test tests/actor-trace-refinement.test.mjs
# Compiles the same .atto fixture corpus via the browser-wasm compiler and
# executes all positive guests through the instrumented browser host:
node tests/conformance.mjs target/wasm32-unknown-unknown/release/atto_compiler.wasm
```

The existing CI workflow builds the compiler with pinned Rust 1.85.1, runs
the Node negative tests, and executes the actual compiled Wasm guests. Its
exact-head checkout, compiler digest and all job step results are required
before claiming any PASS. A source file alone is NOT a guest execution receipt.

### Non-claims

- These events are observed at the browser host's Wasm import/export boundary,
  **not by instrumenting machine-code stack frames or every instruction**.
- They prove only that the observed, successful finite test histories conform
  to the oracle, not all possible histories or an unbounded theorem.
- They do not cover an actor restart, physical heap reclamation, crash recovery,
  OS isolation, simultaneous receives, critical read/write scopes, Java,
  LLVM, .NET NativeAOT, Forge or other independent backends.
- There is no successful compiled guest proof until an exact-head runner
  executes the compiler build, complete conformance test and negative suite.

Next: implement a shared versioned JSONL trace contract with actor generations,
linearization points, CONTROL priority, cancellation and terminal barriers,
then add independent adapters for production runtimes; test true interleavings
using a model checker instead of treating this serial-host oracle as full parity.

## Scalar accounting refinement on the actual guest trace path

The existing identity/FIFO verifier now independently projects every validated trace into the scalar mailbox settlement reference (model blob 9ec08afc69eb883f389bf2a372c4f36f3694896f). The projection tracks q (queued), i (in-flight), a (admitted), c (completed) and d=0 for this successful serial subset. At each transition it checks a=q+i+c, queue capacity, one in-flight receive, and zero terminal debt; final counts must agree with the original identity oracle. Actual cancellation, drop, restart, and reservation events are not observed by this browser host and remain unqualified.

Authoring-tool replay: 923 canonical two-actor send interleavings accepted and 6460 malformed trace variants rejected, using the projection function. These are synthetic host tests; hosted Node suite and compiled guest execution remain required. Existing compiler workflow invokes the original verifier, now including this projection, with no change to guest acceptance expectations.

Integration hardening: the 923 positive and 6460 negative accounting-corpus histories now also exercise the complete identity/FIFO-plus-accounting verifier. Four count-preserving identity and generation mutations demonstrate that the scalar projection is necessary but insufficient; it must never independently authorize guest trace acceptance. These are synthetic tests, not new guest evidence.
