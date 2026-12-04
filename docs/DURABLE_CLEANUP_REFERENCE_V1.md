# Durable cleanup continuation ABI — executable reference v1

Status: **REFERENCE_ONLY**, companion to atto-spec #512 and common-source #240.
Not a change to the production atto.task.v1 ABI, not an actor or attoc-generated
guest qualification, and not a substitute for the owned pending Future profile.

## Restricted profile

Two statically provisioned context slots; up to three unique lexical cleanup
sites per invocation; one scalar i64 capture per site. Trusted serial host
dispatch; no arbitrary handler calls, captures requiring destruction, recovery,
nested frames, handler suspension, or concurrent access. Fixed linear memory
with no imports, no allocator dependency and no separately allocated closure
objects. The fixed array is a reference representation of execution-context
storage, not a claim of production actor stack placement.

Handle = generation (24 bits, nonzero) plus 1-based slot (8 bits).
Generation exhaustion rejects without wrap. These are local identities, not
cross-actor authority. Context ownership and external callback quiescence
must be enforced by a production scheduler.

| Operation | Admission and effect |
|---|---|
| dc_admit(index) | FREE to RUNNING, next generation; 0 on denial |
| dc_register(handle,site,value) | RUNNING only; unique site, bounded inline scalar, publish last |
| dc_park / dc_resume | RUNNING / PARKED transitions; preserve captures |
| dc_begin(handle,cause,result) | RUNNING to DRAINING; PARKED only permits cancel |
| dc_step(handle) | Consume one newest active record and accumulate scalar trace; 1 for progress, 2 for TERMINAL, 0 on denial |
| dc_pin / dc_unpin | One backing-storage pin lifetime per invocation; not a capture borrow |
| dc_cause / dc_result / dc_trace / dc_steps | Terminal receipt only; zero sentinel outside terminal |
| dc_release(handle) | TERMINAL only, no outstanding backing pin; clear state, allow later generation |

Cause 1 = normal return, 2 = cancellation, 3 = failure. Pending successful
result is snapshotted at drain admission and never rewritten by cleanup.
Failure is an opaque classification, not a typed Error object. The rolling
u64 trace uses wrapping arithmetic solely for the test oracle. The reference
does not define error suppression, recovery precedence or general handler
semantics. The step is atomic in the serial reference; a real implementation
needs an explicit in-flight handler state before any suspension or external
callback. No general transactional capture-construction claim: the single
scalar arrives already evaluated.

The exported memory and dc_storage / dc_storagebytes are trusted harness
introspection only. Production must not expose these as guest authority.
Rejected operations preserve the persistent frame bytes, not compiler scratch
stack bytes. The reference retains static backing through physical retirement.

## Reproduction

From tests/reference with Clang 17, wasm-ld and Node 22:

```sh
exports=$(grep -oE 'dc_[a-z]+\(' durable_cleanup_v1.c | tr -d '(' | sort -u | sed 's/^/-Wl,--export=/' | tr '\n' ' ')
for opt in 0 2; do
  clang --target=wasm32 -O$opt -Wall -Wextra -Werror -nostdlib \
    -Wl,--no-entry $exports -Wl,--initial-memory=131072 \
    -Wl,--max-memory=131072 -o durable_cleanup_v1_O$opt.wasm durable_cleanup_v1.c
  node durable_cleanup_v1.test.mjs durable_cleanup_v1_O$opt.wasm
done
```

Executed each configuration: 384 scenarios, 792 primary-context record drains,
8,304 rejected operations with persistent-storage snapshots, 1,152 successful
retirements, 480 completed park/resume pairs. Includes all permutations of up
to three sites, all three terminal causes, zero through three park cycles,
pin/no-pin, second-context control, stale generation, repeated admission and
immutable signed i64 minimum return. Initial unoptimized test compared all
linear memory and failed due to transient C stack scratch; narrowed to actual
persistent frames, then both configurations passed. No claim of actual attoc
execution or absence of all host-managed allocations.

Source blobs: C 9ddaced46b00d21eb12528efe2d9ea298878ae3e,
Node 45c58b48dfa3cf11224eed35b36da2fcbf2cdc83.
Local Wasm SHA256 O0 94c85d78ce4f280719923eae7971d80dc08c1d43a936ae2db0a3c50d969dd20f;
O2 117a92306a13a9402c2c0c8442b3f5ebaea07700deee4ff10e406cff768a156c.

## Production gate

Keep existing suspension cleanup rejection until actual typed IR reserves
all capture/activation storage, cancellation and ordinary failure route through
the drain, terminal result/error publication follows destruction, and scheduler
retirement fences callbacks and pins. Qualify exact-head compiled guests on
all three outcomes, resource drops, nested frames, migration and allocation
denial. No change to current close semantics or source grammar in this reference.
