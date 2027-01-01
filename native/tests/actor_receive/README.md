# Native receive component pilot

## V1 single-wait component

Run `bash tests/actor_receive/run.sh` from the native crate on Linux with Cargo,
rustc and a system linker. The script builds oresc, emits native objects with
`--actor-receive-v1`, links a fresh driver for each object and checks every reply.
The default scalar path continues to reject actors.

The experimental component grammar accepts one stateless actor with an explicit
suspending receive, an integer payload, a constant timer of 1–60000 ms, and one
output containing the payload with an optional constant addition or subtraction.
See the two fixtures for exact spellings. The actor name begins with an uppercase
ASCII letter. Mail is bound as `mail`. Only one component can be linked per driver.
The grammar is deliberately closed. It rejects state reads, other calls and
additional declarations. This is a local profile, pending language conformance.

## ABI and trust boundary

The native Cranelift object exports three C-compatible functions. All arguments
and results use signed 64-bit values.

| Function | Contract |
|---|---|
| `atto_actor_serial_v1()` | Returns zero for concurrent and one for serial |
| `atto_actor_park_ns_v1()` | Returns the requested timer delay in nanoseconds |
| `atto_actor_reply_v1(payload)` | Computes the output on resume with checked arithmetic |

The host supplies supervision, bounded admission, owned payload storage,
timer registration, wake validation, resume dispatch, retirement and the output
sink. The host owns the fixed two-step control flow. The compiler lowers the
three operations through scalar MIR. The only live data across the timer is an
owned integer. The host uses an empty state access set solely for this closed
profile. Extending it to stateful programs requires checked ownership metadata.
Overflow traps at the native boundary. There is no guest error translation.

## Reading the result

One dispatch thread admits a batch before consuming timer notifications from
a separate timer thread. The host deliberately queues early completions.
The peak counts parked frames with unconsumed wakes, including timers that
may already have fired. It does not measure physical parallelism or throughput.
The paired run changes only the serial qualifier. The negative case must return
a diagnostic and leave no object. The test checks a local quiescence predicate
only. No checkpoint bytes, migration, OresScheduler integration or independent
backend parity are exercised.

## V2 continuation ABI

Use `oresc --actor-receive-v2 source.atto worker.o` for a native Cranelift
object or `oresc --actor-receive-llvm-v2 source.atto worker.ll` for LLVM IR.
The Rust compiler owns both emitters. They share the checked component plan.
V1 still accepts exactly one wait. V2 accepts 1–32 consecutive constant
timer waits before the single reply. No branching source, loops or stateful
actors are admitted. The mode and reply use scalar MIR. The delay sequence
is kept separately in the checked plan.

The trusted host loads one component. It calls `atto_actor_serial_v2()`,
`atto_actor_reads_v2()` and `atto_actor_writes_v2()` with no arguments.
The latter two return empty 64-bit masks only for the closed stateless
profile. Never trust such metadata from arbitrary native libraries.

Call `int64_t atto_actor_step_v2(int64_t pc, int64_t payload, int64_t *out)`
with an aligned writable output word valid for the call. The trusted frame
starts at PC 0. A positive result supplies the next PC and writes the delay
in nanoseconds. Zero writes the terminal reply. Invalid PC (-1) and checked
overflow (-2) leave the word unchanged. A PC is not a wake capability.
Only the dispatcher may advance a live frame using a validated wait ticket.
Retire the frame on completion or error.

Run `bash tests/actor_receive/multi.sh` on Linux with Clang, Rust and Cargo.
The paired test uses virtual time and reversed delivery for equal deadlines.
It cancels every seventh frame on the second wait and injects stale wakes,
duplicate wakes, invalid PCs and overflow. It includes a one-wait regression.
The driver does not claim a durable checkpoint or a second independent frontend.

## Optional OresScheduler probe

Build the matching Java runtime from atto-lang/atto-source.java PR #3985
(revision 4c810d779bdcce32ee1ae7376bddeefaa2764e41). Set ORES_CLASSPATH to
its absolute runtime classpath with dependencies. Run
`bash tests/actor_receive/scheduler.sh` with the project's JDK (22 or newer).
For isolated Java 21 scheduler tests append `--enable-preview -source 21`.
Use only locally compiled trusted test objects. Each process loads a shared
library, passes owned integers across the foreign function boundary, and
uses OresScheduler.sleepNanos for real timers. The single scheduling worker
runs 1,000 receives per mode. The serial driver waits for retirement before
submitting the next message. Peak live admission includes queued frames.
After the final submission the supervisor captures the retirement count
through the DATA gate. The probe checks that admission is paused during
capture and that all 1,000 physical retirements have finished. This count
is host metadata. The V2 guest has no persistent state.
This checks the scheduler bridge independently of full ActorCell dispatch.
The cross-repository test requires an existing classpath and is separate
from the Rust repository's standalone CI.

## Stateful counter (opt-in V3)

From native, run `bash tests/actor_receive/counter.sh`. The Rust compiler
emits Cranelift objects and LLVM IR for the same restricted source shape
as tests/fixtures/receive_counter.atto. It allows 1–32 literal waits and
one terminal critical-write adding the integer payload to a zero-initialized
total. This is a narrow scalar check, not general ownership verification.

The host reads atto_counter_serial_v3(), atto_counter_initial_v3() and
atto_counter_write_pc_v3(). All values are i64. Start at PC 0 and call
atto_counter_step_v3(pc, payload, total, out) with a valid aligned writable
i64 output pointer. A positive result is the next PC with a delay in ns
in out. Validate the matching wake before resuming. Only at the write PC,
take exclusive access, read the current total, compute, then commit out
on status 0 before releasing access. Never retain a state loan across a
wait. Invalid PC (-1) and overflow (-2) leave out untouched.

The one-worker test host uses virtual timers, reverses each admitted
batch and cancels every seventh frame at the second wait. Both modes
must commit 857 updates, cancel 143 and total 429286. Peak live frames
are 1000 for concurrent and 1 for serial. This does not exercise durable
storage, production mailbox dispatch or the standalone compiler repos.

A second V3 probe uses four OS threads for the concurrent actor and one
for serial. Two barriers per wait bracket the native call inside each
dispatch. With one terminal writer held open, every competing writer
must receive Capacity and commit exactly once on retry. The script's
timeout bounds barrier failures.

The trusted host may supply a verified straight-line count (0–32) to
submit_after_stateless_waits. Only successful parks consume that count.
The prefix cannot access actor state. Cleanup always uses the full access
summary, including when cancelled before the first wake. Existing callers
default to zero and retain their original conservative access checks.

### Drained counter handoff

On Linux, counter.sh also runs each emitter as producer and the other as
consumer in separate processes. The fixture fences admission and checks
that suspended frames and outstanding cleanup prevent checkpoint readiness.
After retirement it publishes a versioned scalar record using file sync,
rename and directory sync. A process exiting after file sync but before
rename must leave the committed total of 17 intact. The consumer ignores
pending data, adds 25, and the original emitter checks epoch 2 and total 42.
Tests reject a truncated record, the opposite actor mode and an unexpected
epoch. Both directions must produce identical bytes.

This fixture assumes private local storage and an externally authorized
single writer. It does not authenticate records, elect an owner, simulate
power loss, or migrate live continuations.
