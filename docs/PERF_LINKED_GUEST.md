# Linked profiling registry guest qualification candidate

Stacked on Rust #531 and current main #921 typed cross-file linker. Compile the original backend-owned PerfIds module body with an explicit export header and a separate importing root. Each of seven IDs is checked independently by a real Wasm execution under Node; no source extraction, generated mock module, or host substitute. Wrong-arity and unknown-probe calls must be rejected by the real compiler. The guest must return the expected i64 and have a zero panic code; ambient host calls trap.

Run cargo test --locked --test perf_linked_guest -- --include-ignored --nocapture. The ordinary host test compiles and checks Wasm magic; only the explicitly enabled execution test earns actual guest credit. The workflow runs both. This is a proposed qualification fixture, not an executed receipt. It does not prove bundled stdlib import resolution, clocks, buffers, runtime instrumentation, strict native AOT, or cross-backend parity. Next: qualify pure core policy linking, then typed clock capability and preallocated event storage.

## Optional synchronous trace ABI profiles

The existing `compile()` path remains standard. The opt-in
`compile_scoped_telemetry_gated()` entry point emits an instance-local
default-off control global. `compile_scoped_telemetry_stripped()` emits
zero-valued begin expressions and empty end expressions, removes the two
optional trace imports before function indices are assigned, and retains
the original checked control flow, ownership diagnostics, exception
handling and non-telemetry imports. It intentionally retains residual
cleanup regions, token locals and literal data; this is trace-ABI stripping,
not proof of byte-identical or zero-instruction overhead. Neither profile
covers actors, tasks, heap or specialized coroutine emission. The profiles
are library entry points, not new CLI flags. Diagnostic scopes are not
durable audit or metering. Compiler-generated execution remains required.
