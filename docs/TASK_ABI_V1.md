# Guest task ABI `atto.task.v1` (susp / suspends / await / task)

Status: implemented in the Rust/Wasm compiler; executed in browsers by the
playground's OresVM control loop (`atto-lang.github.io/play/src/ores-*.js`).
It mirrors the Java reference `OresScheduler` turn contract
(`Done` / `Await` / `Cooperate`, scheduler-owned continuation placement).

## Source subset

| Form | Meaning |
| --- | --- |
| `susp fnc f(..): T` / `suspends fnc ...` | Suspending callable. `T` is `int`, `bool` or `void`. `susp` and `suspends` are one effect; writing both is `E_DUPLICATE_EFFECT`. |
| `pub susp fnc main(): int` | Required when any susp callable exists. The module then exports the task ABI instead of `main`. |
| `await f(args)` | Run the susp callable `f` first (like a call that may suspend), resume with its result. |
| `val t = task { ... }` | Start a task now; `t: Future<int>`. The body must return `int`. |
| `do task { ... };` | Start a detached task (no Future, no value). |
| `await t` | Park until the `Future<int>` settles. |
| `await` of a checked `int` expression, including `x \|> await` | Current task ABI evaluates the ready scalar and makes one local `COOPERATE` turn before completion; no host dependency request. Explicit suspension coloring and live-loan restrictions still apply. |
| `await sleeper(100ms)` | Park on a host timer. Duration literals `Nms` / `Ns` are only admitted here; an `int` millisecond expression also works. `0ms` yields. |

`await` is legal only as a statement-level operand inside a top-level susp
callable: `val x = await e;`, `x = await e;`, `await e;`, `return await e;`.
Nested awaits (`await f(await g())`, `stdio.println(await f())`) are hoisted
into temporaries in left-to-right order. Awaits behind `&&`/`||` right
operands, ternary arms, `elif` conditions, `for` headers or match guards are
rejected rather than evaluated eagerly. `while (await c)` is rewritten to a
loop that re-awaits `c` before every iteration.

Task bodies capture enclosing **immutable** bindings by value (`val`,
`const`, non-`mut` parameters). Capturing or assigning a `let` binding is
`E_TASK_CAPTURE`: a task never aliases a caller's mutable local.

Not lowered yet (positioned diagnostics, no artifact): suspending lambdas,
susp methods / actor receive handlers, `try`/`defer`/`recover` in susp
callables outside the restricted persistent scalar defer slice below, await inside generator `for-in` bodies, `Future<T>` other than
`int`, select/channels/cancellation.

## Lowering

The ordinary checker types a susp body; `await` becomes `TStmt::Suspend`.
The task planner (`src/check/task_plan.rs`) flattens only statements that
must be resumable (they suspend, return, or `break`/`continue` out of
themselves) into PC-addressed steps; everything else stays an opaque `Run`
segment emitted by the ordinary statement emitter. Each susp callable becomes
`resume_k() -> i32`; all parameters and locals live in frame slots and are
reloaded on every resume, so nothing depends on a discarded Wasm stack.
Back-edges of flattened loops spend a per-turn fuel budget (4096) and then
`COOPERATE`. Ordinary loops directly in a task or nested under blocks/if
also flatten even without explicit awaits. A live enclosing lexical loan
is conservatively rejected at ordinary loop entry (including for initializer
and update) in a susp callable; a loan whose lexical scope ends before the
loop or each back edge remains admissible. This is not a whole-call-graph
preemption guarantee: synchronous callees and opaque iterator/critical
scopes still require separate bounded-work and lifetime qualification.

## Guest surface

Custom section `atto.task.v1` = one byte `01`. Exports (no new imports):

| Export | Signature | Meaning |
| --- | --- | --- |
| `atto_task_main` | `() -> i64` | Frame handle of the root task (main). |
| `atto_task_resume` | `(i64 handle, i64 wake) -> i32` | Ordinary ABI: run one turn with the resolved value. |
| `atto_task_request` | `(i64 handle) -> i64` | Payload of the last suspension on a LIVE frame (child frame handle, Future token or milliseconds). DONE/CLOSED/RUNNING handles trap. |
| `atto_task_result` | `(i64 handle) -> i64` | Result of a DONE task (`bool` widened, `void` = 0). |
| `atto_task_close` | `(i64 handle)` | Recycle a LIVE/DONE frame. |
| `atto_task_wake_epoch` | `(i64 handle) -> i32` | Read the current checked-resume epoch on a LIVE frame. |
| `atto_task_resume_checked` | `(i64 handle, i64 wake, i32 epoch) -> i32` | Consume the matching epoch and run one turn. |

Build with `attoc --checked-task-wakes-v1 FILE -o OUTPUT.wasm` or call
`compile_checked_task_wakes` to add the checked exports and the
`atto.task.checked_wake.v1` marker. The ordinary compiler retains its existing
exports. The optional checked path starts by resuming a new frame with epoch 0. After every
suspension or cooperative yield, the host captures the full frame handle and the
current wake epoch together when it registers a completion. The host supplies that
pair on resume. Repeated or delayed notifications for an earlier turn trap before
advancing the frame. The checked guest exports only the epoch-checked resume operation. Legacy hosts
can continue using ordinary artifacts with `atto_task_resume`.
At epoch `2147483647` the frame can be closed but cannot resume again. Recycling a
frame clears its wake epoch and changes its handle generation. These are local
scheduler checks and assume trusted access to guest memory and the host's callback
registration. They do not cancel producers or replace select's retirement rules.

Step status from either resume export:

| Status | Name | Request | Host action |
| --- | --- | --- | --- |
| 0 | DONE | — | Read result, close frame, wake awaiters. |
| 1 | CALL | child frame | Run child before other ready work; resume caller with its result. |
| 2 | AWAIT | Future token | Park until settled; await cycles are `E_DEADLOCK`. |
| 3 | SPAWN | child frame | Register child (FIFO), resume caller first with a new Future token. |
| 4 | DETACH | child frame | As SPAWN, resume caller with 0. |
| 5 | SLEEP | milliseconds | Park on a reactor timer (0..60000 ms). |
| 6 | COOPERATE | — | Requeue behind already-ready work. |

Frames are fixed 552-byte, 8-aligned, generation-fenced arena blocks
(handle = `generation << 32 | offset`); every export revalidates the
handle, exact allocated frame start and state, so a stale or interior
handle traps with `panic_code = 7` (invalid task handle/state). An allocation-start bitmap reserves the final 16 KiB of the fixed 1 MiB
linear memory from all task-module allocations (usable heap ceiling 1,032,192
bytes). Lookup uses a fixed number of operations independent of frame count;
frame layout and exported signatures are unchanged. The bitmap is not isolated
from arbitrary host writes to exported memory, and this is not a physical WCET
or cross-actor authentication guarantee. Future tokens are host-issued;
the guest never sees another task's frame handle.

Programs without susp callables are byte-identical to the previous compiler.

## Restricted persistent scalar defer slice

Only top-level explicit identity-free scalar capture factories with non-suspending scalar print handlers, straight-line scalar assignments, literal 0–60000ms timer waits and final scalar return are admitted. No actor receive, recover, try, arbitrary calls or failure edges, child waits, borrowed/owned values, dynamic registration or suspending handlers. Captures and activation slots use existing fixed frame storage, not separate closure allocations. On normal return the result is stored before LIFO drain. Trusted host close of LIVE runs the same static LIFO handlers using a reserved internal PC, after the host has established physical quiescence. DONE close never invokes handlers again. A host observer trap leaves the frame RUNNING and ineligible for recycling. This does not implement general cancellation, physical callback pins, no-allocation admission or guest-wide zero-GC. The host must not resume a closed frame or invoke close from an unquiesced callback. Existing scalar tasks without cleanup retain their previous behavior.
