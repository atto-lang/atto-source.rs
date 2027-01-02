# Durable counter restart qualification

From native, run `bash tests/actor_receive/checkpoint.sh` on Unix with Rust, Cargo, clang and GNU timeout.

The opt-in oresc flags `--checkpoint-v1` and `--checkpoint-llvm-v1` accept the closed Counter fixture with checked addition or subtraction. Both use the same Rust frontend. The first emits a Cranelift object and the second emits LLVM IR. No other actor shape or general effect inference is supported. The grammar requires suspends, releases the critical-write scope before checkpoint! self and retains only an owned integer result for reply.

The generated ABI takes pc, state, mail and an output pointer. On entry at pc 0 it returns 1 with a staged integer, requesting a checkpoint. Only after durable success can the host resume at pc 1 with that integer and return 0 with the reply. Invalid pc and signed overflow return -1 and -2 respectively and leave output untouched. The trusted host owns the pc, validates the wait and fences failures.

The first process exits with code 73 after durable commit and before replying. A second process validates the supervisor-selected snapshot, recovers the reply and handles the single queued successor. A third validates the second checkpoint. Both code generators must recover each other's files. The test also rejects duplicate publication, stale versions, truncated bytes and a different update operation.

## Host completion interface

`checkpoint::queue(n)` returns a queue and one reactor driver. The limit of
1 through 1024 now includes every in-flight write. A full queue returns
`Busy` and a retired driver returns `Offline`. The host polls
`Driver::poll_next` until Pending, registering each Request with an
asynchronous provider before polling again. A pending driver is woken by
submission, settlement or the last sender closing. The driver reports
end of stream only after all producers and accepted work have retired.

One write per actor may be in flight. Other actors can progress past a
stalled write. Keep each request until physical completion, then return
the exact actor, incarnation and version with `Request::complete`. Losing
the receipt cannot cancel accepted work. A lost request or mismatched
key reports `Unconfirmed` and abandons queued successors for that actor.
The supervisor must fence new submissions and reconcile uncertain keys
before retrying. The transport does not decide which version is authoritative.

On Unix the host can give `checkpoint::stream::Transfer` a fresh connected
stream to a trusted local provider. Transfer exclusive ownership with
no descriptor aliases. Call `advance` once and rearm the returned interest
on would-block. Unregister on settlement or before dropping an expired
transfer. Each connection carries one immutable record. The header contains
the actor, incarnation and version as big-endian u64 values and the body
length as a big-endian u32. The provider must acknowledge the first 24 bytes
only after durable publication and must close on failure. The host must
arrange nonblocking connection setup, deadlines and provider authorization.
There is no default disk provider or blocking fallback.

The `nio` case withholds reads on one saturated socket while a second actor
gets a split acknowledgement and resumes compiled code. It then sends a
stale key to the first actor. The controlled peer proves transport progress
and rejection behavior only.

The optional [PostgreSQL provider](../../persistence_postgres/README.md)
accepts requests directly from the same driver. Each lane uses a
nonblocking local database connection. Activation advances a durable
incarnation and publication checks it together with the next version.
An uncertain outcome requires reconciliation and fencing before another
turn. The provider retains one supervisor-validated snapshot per actor.
The host must opt in and supply a bounded set of lanes.

The old synchronous filesystem oracle lives in `qualification/checkpoint_fixture.rs`
and runs only in the standalone crash and codec tests. It uses a trusted private
directory and known incarnation numbers. The runtime no longer exports
`Worker::run` or `persist_local`. Production use requires supervisor arbitration,
independently validated metadata and a durable inbox/outbox.

## Ordered restart and retry qualification

The separate batch profile uses the same compiled guest with the native durable_inbox module. It commits one turn per process. The local supervisor opens a dedicated private directory, acquires a nonblocking exclusive advisory lock, validates a contiguous set of immutable version names and decodes the latest entry before admitting work. A numeric version is an expected head. Only explicit zero can provision an empty directory. The latest selector refuses to initialize empty storage. Pending staging files, gaps, unexpected entries and malformed newest records stop activation.

The envelope holds one counter, the pending FIFO, a contiguous committed sequence and a receipt window for one authenticated producer stream. The fixture limits pending inputs and retained replies to eight each. A retry with matching sequence and payload returns a cached reply or pending status. A mismatched payload, gap, expired sequence or attempt to bypass the head fails. No acceptance is durable until the complete envelope is published. A sender must retry unconfirmed submissions with the same sequence and payload. An overflow leaves the previous checkpoint authoritative.

The restart test alternates code generators between processes. It loses a reply after publication, cancels a parked receive before publication, and checks that ten committed messages give a final count of 32. This exercises local state and inbox recovery only. No guarantee extends to arbitrary external effects. The directory lock requires cooperating processes on one filesystem. This unpruned fixture scans all names on startup and cannot detect deletion of a complete suffix without an independent trusted watermark.

## Local lifecycle and process handoff

The life fixture uses a trusted supervisor and pre-provisioned per-actor directories. It checks the actor identity, supervisor and expected revision under the same exclusive journal lock that guards publication. Every accepted transition advances the revision. A handoff preserves queued inputs and receipts. Even after ownership returns to the same supervisor, old revisions cannot publish. A fork creates a dormant child in an empty journal with a distinct identity and explicit supervisor. It copies only the scalar value. A subsequent turn can wake a dormant actor. Separate native processes race for one revision and exactly one may commit.

The fleet fixture parks 1,000 distinct compiled counter invocations before dispatching checkpoint futures to a shared bounded storage queue. A coordinator polls receipts by wake index. It resumes and retires each frame, creates an independent child, seals the original dispatcher and records hibernation and handoff. A second process uses LLVM-generated code to validate each child and resume each original actor with the pending second message from Cranelift. The test needs at least 2,048 available file descriptors. Its temporary directory is private and discarded after the run.

These lifecycle commands are supervisor operations. Only the counter update and checkpoint continuation are AOT guest instructions. This test exercises overlapping actor lifetimes on a local filesystem. It does not measure parallel CPU throughput, prove zero leaks, implement distributed consensus, or transfer a live stack. Supervisor IDs in the harness are test inputs and confer no authentication. Blocking setup, journal scans and administrative writes are test-only operations in this standalone coordinator.

## Linux three-process stress test

The final section of checkpoint.sh runs cluster.sh with the two addition binaries on Linux. It requires a 4,096 descriptor limit per process, space for 60,000 small records plus directories, and a private local filesystem with advisory locks. The test supervisor waits until all three workers have parked their disjoint groups of 3,334, 3,333 and 3,333 actors. Each worker uses one bounded storage queue and polls batches of up to 512 receipts. The queue limit is unchanged.

Each actor starts with two ordered inputs. After the first update, a source writes an independent fork, hibernates the original, then publishes the handoff. The controller kills its own first child with SIGKILL while that child holds a journal lease after publication. The survivors must recover the lease, check the ownership revision and child contents, and process the pending second input. They reopen every original and verify its final count, cached second reply and empty pending queue. The negative authorization check uses the old supervisor with the current revision. The script checks the forced exit status and the exact number of verified actors per source.

The METRIC label identifies the original shard, including when another process verifies it. Each worker compares its descriptor count with its own baseline after retirement and recovery. The /proc readings are process samples including the observation itself. Retained RSS is not live allocation accounting. This test uses a finite two-message workload, shared storage and a post-publication failure. It cannot establish power-loss durability, remote consensus, continuous throughput or absence of leaks. The separate common-source copy-on-write prototype is not used by this fixture.

## Linux allocation balance

Run `bash native/tests/actor_receive/checkpoint.sh` from the repository root.
On Linux with glibc the script builds a separate `--cfg fleet_memory` binary
using the compiled subtraction counter. Four cycles in one process each start
1,000 actors, publish their independent forks, hand off the originals and
resume them. After each driver drains and the fleet returns, the test requires
the same number of live Rust allocation blocks, requested bytes and open
descriptors as before any actors were created. A timed channel receive warms
thread-local state first. The cold and warm counts are both logged.

RSS and anonymous RSS are observations in KiB. The final `malloc_trim(0)`
is a diagnostic performed only in the test binary after all cycles. A decrease
shows pages returned by the allocator. The result depends on the allocator
and OS, so neither a specific RSS nor a successful trim is required. Allocation
balance cannot detect offsetting ownership errors, direct C allocations,
external mappings or resources outside this process. The separate three-process
crash scenario runs with its usual allocator.
