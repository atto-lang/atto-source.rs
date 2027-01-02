# PostgreSQL checkpoint provider for Unix hosts

This optional crate accepts real `checkpoint::Request` values from the
[native dispatcher](../tests/actor_receive/CHECKPOINT.md). The default
compiler build does not depend on it. A trusted supervisor selects the
provider. Each lane uses one dedicated PostgreSQL session on a Unix
socket. Tokio drives reads, writes, timers and the connection task.
The client uses an explicit role and database and performs no DNS lookup,
synchronous file I/O or work on a blocking thread pool. PostgreSQL owns
the storage barrier outside the actor runtime.

## Provisioning

Apply [schema.sql](schema.sql) once to a private database. Use an
administrator-owned permanent table with the supplied constraints. Keep
DDL, triggers, rules, replication policy and schema changes under the
administrator's control. Grant the trusted supervisor schema usage and
SELECT, INSERT and UPDATE on the table. Keep the supervisor's socket and
database role inaccessible to guests. Use a protected Unix socket with
local peer authentication. Do not share a database namespace between
unrelated tenants. This provider accepts opaque supervisor-validated
snapshots of 1 through 65,536 bytes.

Use a running Tokio executor with I/O and time enabled. Bound the
number of lanes by the database connection budget. Keep more than one
lane for independent progress, reserve capacity for supervisor recovery
and enforce a finite queue limit. Poll the dispatcher only when a lane
is available. Never wait for one publication before servicing other
eligible lanes. A single lane serializes its own operations.

1. Connect with `Lane::connect(socket, role, database, deadline)`. The
   path names the socket itself, including its port suffix.
2. Call `activate(actor, 0, deadline)` once for a new nonzero actor ID.
   The returned incarnation is 1. For failover, independently authorize
   a takeover and pass the previous incarnation. Concurrent attempts on
   the same epoch have at most one winner. Validate the returned bytes
   before running a new actor. The snapshot's original writer can differ
   from the new owner.
3. Use that incarnation in the dispatcher and advance the version by
   exactly one from the last snapshot, starting at 1. Activation preserves
   the version. Submit each detached request to `Lane::publish`. Only a
   matching update followed by a successful transaction commit releases
   a positive receipt. A cancelled waiter does not revoke the request.
4. Use an absolute Tokio deadline for every operation. A timed-out or
   dropped transaction retires the session. Replace that lane. A late
   commit may still be visible. Stop submissions for the affected actor,
   reconcile using `inspect` and fence with `activate` under the row lock.
   Use the snapshot returned by the successful activation for recovery.
   An inspection can race a late commit and grants no ownership. Retrying
   an uncertain activation also requires an independent ownership decision.

The database retains only the latest snapshot. It rejects a stale writer,
a duplicate version and a gap. A successful commit relies on PostgreSQL's
local WAL durability and the storage device honoring flushes. The provider
checks synchronous commit, fsync, full-page writes and table persistence.
Storage administrators must keep these properties stable throughout a run.
There is no claim of replicated durability, arbitrary external effect
deduplication, mailbox persistence or isolation from an untrusted host.

## Verification

Run `cargo test --locked --lib` here for checks without a server. The
[postgres job](../../.github/workflows/native-actor-receive.yml) also
creates its own private cluster with TCP disabled. It waits for PostgreSQL
to report a real row-lock conflict and confirms a sibling's write and read
on the same single-threaded runtime. While two of three queue slots are
held by the stalled actor, another actor uses the remaining slot for 64
commits. The test reports receipt latency including capture, publication
and settlement, then checks timeout and dependent receipt failure.
It stops the server in immediate mode and requires WAL replay. After restart
it verifies the 64th version and tests competing activations, stale writers,
cancellation and a maximum-size snapshot. Finally it converts the disposable table to
unlogged storage and verifies refusal. Run those phases only on a fresh,
disposable cluster. This is a server crash test. Power failure and
distributed failover need separate qualification.
