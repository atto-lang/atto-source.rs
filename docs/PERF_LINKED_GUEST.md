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

### Scalar-leaf cleanup elision (candidate)

The stripped profile additionally rewrites an entire checked scalar leaf
only when every statement and expression belongs to a closed allowlist:
scalar locals, arithmetic, boolean operations, conditionals, loops and
returns, plus exact compiler-generated scope blocks with a matching
opaque token and singleton span-end finalizer. Guest calls, host I/O,
ordinary try/defer/recover, ADT propagation, unknown operations and
catch-depth modules are not admitted to this optimization. Those functions
retain their checked unwind regions and use trace-ABI stripping only.
The admitted function loses the private token assignment, diagnostic
try/finally and function unwind frame. Locals, string data, module
exception metadata and helper functions are not compacted. Artifact
tests compare the admitted main's executable instructions (excluding
local declarations) to its uninstrumented equivalent and separately
require ordinary finally I/O to survive. Actual compiler execution is
required before qualification; no general full-stripping claim.

### Closed scalar local and module compaction

After diagnostic-only cleanup elision, a two-pass slot walker retains all
parameters and every read or write (including write-only assignments).
It validates declared slot types and compacts the surviving locals in
original order. Unknown IR or malformed slot metadata rejects the entire
candidate rewrite. No general dead-store or trap-elimination optimization
is attempted. For a module containing only closed scalar leaves and no
non-telemetry imports or memory features, the stripped opt-in ABI also
drops unused data and the obsolete exception tag. Other modules retain
their data and exception metadata. Function names use the emitted import
index space. Whole-artifact equality and interleaved-local regression tests
are authored; they require actual compiler execution before qualification.
