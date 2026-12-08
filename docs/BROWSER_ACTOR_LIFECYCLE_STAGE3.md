# AttoLang browser actor lifecycle — Stage 3 private subset

**Status:** experimental, source-owned implementation only; not public release
authorization. Independent review and exact-head CI are mandatory.

## Language boundary

The existing stage-2 send(int) returns Result<void, SendError> for
**mailbox admission only**. It never proves that the handler ran. Stage 3
additionally admits only the terminal await actor.get_done() statement as the
final direct statement of a void main():

    define actor Worker as
      receive(msg: int) -> int { return msg + 1; }
    end

    pub fnc main(): void {
      val worker = spawn Worker();
      val accepted: Result<void, SendError> = worker.send(41);
      await worker.get_done();
    }

The compiler emits the atto.actor_join(i32 handle) -> void import to register
the terminal structured join. This import does **not** block Wasm or claim
completion. The guest returns from its only admitted await position, then
the browser host drains the admitted queue, explicitly closes the actor,
and suspends using a JavaScript Promise until the child Worker sends done.
The browser result is reported only after verified terminal acknowledgment.

Arbitrary await expressions, statements after the terminal join, nested
awaits, non-void main joins, get_done as an unawaited task value and
non-actor joins fail closed without producing guest bytes. The compiler
does not yet preserve general suspended Wasm frames, continuation locals,
Task<T> or full Result<T,E> generic types. No general async/await claim.

## Host lifecycle state machine

Each actor owns a dedicated Worker and Wasm instance. Its host task exposes
a genuine asynchronous get_done() Promise with one terminal resolution.
States: starting -> ready -> draining -> closing -> completed, or failed /
cancelled.

- admit(i64) linearizes into a host-owned FIFO queue (32 messages maximum)
  before any child delivery; status 0=Ok, otherwise Err(closed/full/invalid).
  Object/class/pointer transport remains forbidden.
- drain_and_close() closes admission, waits for child readiness, sends each
  queued message and waits for its reply before sending the next.
- The parent then sends {kind:close} and waits for the child's terminal
  {kind:done,processed:N}. Both sides must agree on N. Worker termination or
  postMessage alone never resolves the completion task.
- Receive traps report E_ACTOR_PANIC_<code> where available. Worker/protocol/
  clone errors, missing done, stalled handler, or cancellation reject the task.
  Timeouts and cancellation terminate the child. Late messages cannot
  resurrect an already terminal task or convert failure to success.
- Actor completion is scoped to one browser program invocation: all spawned
  workers are drained/closed before reporting successful main completion.
  Terminal source await explicitly registers a join for its actor.
- actor_join and actor_send cannot execute inside actor receive handlers.
  Compiler transitive host-effect checks remain active for helper call graphs.

## Stage 3+ source-owned protocol hardening

Each accepted parent-to-actor message carries a zero-based monotonically
increasing integer sequence number. The dedicated child Worker checks that
the sequence matches its completed-message count before executing receive().
Every reply echoes this exact sequence number; the parent verifies that it
matches its current pending delivery. Duplicate, future, malformed, missing
or replayed response IDs therefore **fail closed** instead of acknowledging
another queued message. Signed i64 payloads remain the only admitted
transfers; the sequence number is protocol metadata, not user data.

Fault codes received from a worker must be a bounded (up to 128-character)
ASCII E_ code; arbitrary user-controlled error strings are mapped to a
fixed E_ACTOR_FAULT code. The completion task never resolves on a reply,
successful admission, or termination; only close plus the checked child
done(processed) event can complete it.

Expanded verification includes constructor and transport validation, i64
extrema, zero-message close, duplicate drain and ready messages, replayed,
out-of-order and malformed reply sequence IDs, cancellation during delivery,
missing/incorrect terminal acknowledgements, protocol faults, synthetic
clone faults, independent multi-worker lifecycle outcomes and a deterministic
seeded 32-turn FIFO stress model. Browser tests execute actual compiled
Atto source using nested Web Workers for both i64 limits, zero-message
completion, multiple actor joins, overflow after an earlier valid reply,
mailbox capacity at terminal join and post-await rejection/recovery.

These checks **do not** certify a general async/await state machine or
cross-tenant protection; the supported source suspension remains terminal
structured join only, and the worker is not an OS security sandbox.

## Stage 3++ cancellation and import-boundary audit

Cancellation is an immutable terminal outcome. A resolved ready Promise
can race with synchronous cancellation before the awaiting drain resumes.
Likewise, a reply Promise can resolve immediately before cancellation, or
the on_reply observer can cancel the actor. A resumed continuation must
check the actor's terminal state *before changing it* and before invoking
reply observers, sending another message, or issuing close. The original
terminal Error object remains stable for all subsequent observers. Failing
to recheck would allow a cancelled actor to become draining/closing again
and could permit an invalid done acknowledgement to change observable state.

A single source-owned strict guest-import validator now runs in both the
compiler worker and the child actor worker. Import entries must use the
exact module name atto, one of the eight explicit capability names, kind
function, and at most one occurrence per name (no alias slots). More than
eight imports is rejected. This is *name/kind/uniqueness* validation; it
does not prove the binary matches the exact expected function-signature
types. The compiler-produced guest remains provenance-pinned, and any
future untrusted guest loader must additionally validate typed ABI
signatures before use.

Regression gates cover cancellation between a ready resolution and its
scheduled drain microtask, between a reply resolution and the awaiting
observer, observer-initiated cancellation, multimesage cancellation,
first-error preservation and 128 deterministic ready/cancel interleavings.
Node tests construct actual valid Wasm modules containing duplicate,
foreign, global, memory and table capability imports; Chromium tests inject
malformed Wasm import modules into a real child worker and require rejection
before actor instantiation. These tests are not full tenant-isolation proof.

## Evidence requirements and deferred semantics

Source-owned CI executes native Rust, builds the real wasm32 compiler, runs
native-vs-Wasm conformance, Node lifecycle/race tests and Chromium source to
compiler Wasm to guest Wasm to dedicated actor Worker scenarios. Tests must
prove terminal join succeeds only after child acknowledgement, and rejects on
actor panic, cancellation, timeout, stale acknowledgments, or protocol faults.

**Not implemented:** supervisor priority CONTROL path, actor-owned arena
reclamation, separate Wasm stacks, general task suspension, resource capability
revocation, true cross-tenant OS sandboxing, production scheduling, Java/LLVM
or five-backend parity, public playground artifact approval. A Web Worker is
not an OS security sandbox.

Do not transfer source/compiled artifacts or publish to Pages without separate
independent source/disclosure approval and public Pages protections, as
recorded in https://github.com/atto-lang/atto-lang.github.io/issues/5 .

## READY observer parity refinement (2026-11-20)

The browser host's `ActorSession` now exposes `get_ready()` as the stable,
shareable, zero-argument initialization observer. It returns the same Promise
on repeated calls; `get_done()` remains an independent, stable completion
observer. The host session keeps the actual promises internally as
`_ready_task` and `_done_task`, **not** public `.ready`/`.done`
property aliases. Mailbox registration and bounded admission happen during
plain spawn, before the worker sends READY. `drain_and_close()` awaits the
explicit readiness method internally, but callers do not have to await READY
just to hold or later connect a typed actor reference.

A startup failure, cancellation or timeout rejects `get_ready()`; late
READY events cannot resurrect an actor that already failed. A successful
READY remains observable even after `get_done()` has settled. READY does
not prove any message was delivered or that the actor exited.

**Stage-3.1 terminal READY source lowering (candidate; not yet CI-proven):**
the Rust guest compiler now admits `await actor.get_ready()` **only** as the
last statement in a `void main()`. It emits an `atto.actor_ready(i32)` Wasm
import DISTINCT from `atto.actor_join(i32)` for terminal DONE. The host
records the READY barrier during the synchronous Wasm call, and actually
awaits the worker's READY acknowledgement before reporting success and
closing the structured scope. The child worker can link the full guest
module but always rejects attempted use of `actor_ready` within its own
receiver execution domain (`E_ACTOR_NESTED_READY`). Invalid handles fail
closed. Neither a synchronous import return nor host promise creation is
mistaken for a completed Future.

**Important scope limit:** there is no resumable Wasm continuation after
terminal `await get_ready()`. Arbitrary source suspensions, `await spawn`,
nonterminal `await get_ready()`, Future-valued expressions and continuous
`pipe!/rpipe!` are still rejected before guest emission. Automatic
structured-scope drain after the terminal await is distinct from READY
itself. Tests require exact guest import identity, real Web Worker READY
acknowledgement, startup failure and typed no-artifact negatives. The
source/guest changes are staged, **not** a published compiler update or
proof of all-backend actor parity.

Canonical target specification:
https://github.com/atto-lang/atto-spec/pull/148
and 11-backend fixtures:
https://github.com/atto-lang/atto-platform-conformance/pull/237 .

## Worker incarnation fence (2026-11-20 candidate)

Every `ActorSession` is assigned a monotonically increasing, parent-worker
local incarnation ID when its child Worker is registered. The initialization
message includes that ID; child READY, per-message DATA reply, error, and DONE
acknowledgments repeat it. The parent compares it before affecting any
pending future, delivery receipt or terminal outcome. The parent also includes
it in subsequent DATA and close commands and the child rejects mismatches.

The exact committed host/session and child-worker modules passed **15+6
isolated-V8 protocol checks** covering stale READY, DATA reply and DONE
acknowledgments. Full `node --test`, native `cargo test`, Wasm guest emission
and actual Chromium browser guest execution on the current source head are
**not** verified: the source CI and token-free private Actions mirror both
failed before runner allocation. The private mirror is a test artifact, not a
release build, and contains exact SHA-verified source blobs.

A monotonic incarnation counter is an internal stale-event fence, not a
cryptographic capability. It does not authorize communication between
TenantVMs or replace sender/recipient capability validation, supervisor
CONTROL authentication, generation checking on external endpoints, or
platform sandboxing.

Integration: incarnation and sequence checks are conjunctive; READY remains a separate observer. The shared import contract includes actor_ready, with child use denied. Current combined candidate requires fresh executed qualification.

## ABI version boundary: browser integrated.v1 vs experimental scalar.v0

The separate exploratory PR #19 exposes `compile_actor` and standalone,
import-free actor guest bytecode with only `receive(i64)->i64`. This is **not**
the integrated browser actor ABI in this branch, and its `compile_actor`
entry point is **not** silently included in the public browser compiler.

The browser IDE uses the integrated compiler contract: `main` plus
`atto_actor_receive_<id>` handler exports, with controlled actor imports for
source `spawn`, `send`, and terminal `get_done`. The standalone `receive`
export is explicitly rejected with `E_ACTOR_ABI_MISMATCH` **before actor
worker execution**, not aliased or guessed. The staged public host contract
at `cf9fec5f6957fc5b1c53e204b2c39b5e84af5b35` contains a valid standalone-v0 Wasm negative fixture, plus
successful integrated-v1 actual-worker tests. Do not combine these ABIs by
copying PR #19's `compile_actor` into the integrated source/compiler without
an independently reviewed versioned API and full cross-mode negative tests.

This branch does not publish private compiler Wasm to GitHub Pages. Release
requires source provenance, a reviewed exact compiler digest, independent
review, and the Pages protections in atto-lang/atto-lang.github.io issue #5.

## Browser worker protocol v1 sequence fence — exact candidate pin

The source-compiler-to-public-IDE test now pins the reviewed public host
`823b6b10400597e2a9e52221d7c20872f1cf16de` (PR #21), where actor workers enforce protocol version 1,
monotonically increasing per-actor message sequence numbers, actor-ID matching
on readiness/reply/terminal ACK, and fail-closed cancellation during the
readiness continuation and reply callbacks. The public host itself has real
Chromium replay rejection and Node fault-injection receipts. The candidate
compiler must be tested against this exact frontend snapshot without copying
any private source/binary into a public branch or triggering Pages deployment.

## Exact four-actor stress-tested browser host

The private-source Chromium integration suite now pins public source-only
playground host commit `133bb2d1479f7fec5aa0615ff85fcd0f07ebb4cb`, which passed 59 Node tests
(including 120 deterministic lifecycle fault trials and 40 simultaneous
four-child cancellations) and 30 real Chromium E2E scenarios. Executable
source-free Wasm fixture verifies 4 x 32 admitted FIFO actor messages,
4 rejected 33rd sends, separate actor-local mutable state, a rejected 5th
spawn, and a one-shot parent runner. These are host and bounded runtime
receipts; this private compiler candidate remains unpublished and requires
independent approval before any public release.

## Parent-owned actor scope: exact public frontend

The compiler-in-public-IDE candidate is now tested against public frontend
PR #21 exact `802bbcbcfce1ddee0db80b5bde3494ba606048a2` with parent-owned scope, concurrent child draining,
deterministic stdout, fail-fast cancellation of all still-live siblings,
one-shot runner admission and typed/memory-bounded guest Wasm admission.
This public frontend passed 64 Node tests and 31 real Chromium scenarios.
The source checkout remains immutable and is **private CI rehearsal only**:
no copying of private compiler artifacts into public GitHub Pages.

## Exact public release-governance candidate pin

The private compiler candidate suite now checks out the exact **latest**
public host PR #21 head `36f82281adf29a08eef696754a83ba66425bab04` to include its
fail-closed `workflow_dispatch` governance preflight, GitHub Pages
administrator checklist, CODEOWNERS, and the previously tested
parent-owned actor runtime. Public PR smoke/release verification is
source-only and does not activate the protected deployment job.
Do not treat the guarded workflow or CI success as live publication.

## Final read-only governance token fix and compiler candidate pin

The public frontend reference is now exact `fbaf1e7cc6a974cac659aea8ac0e732c3dc5bc86`, including
read-only `actions:read` and `pages:read` GitHub API scopes for release
verification and source-only regression tests. Public host PR #21 at
that head passed 64 Node tests, 31 actual-browser tests and 14 guarded
release-package tests (release workflow deploy job was skipped).
CI checks class, enum, and per-actor Web Worker execution against this exact
host without publicly publishing the candidate compiler or setting approval.

## Strict Wasm-start admission and unfiltered required checks

The actual browser compiler candidate suite pins public playground source
`335ed06a0963a445a568ae86e20e9e6bad354a81`, where both runtime domains reject valid Wasm modules
containing start functions, the child has the same bounded bytecode admission
as its parent, and parent cancel-before-init is terminal. A source-backed
temporary browser fixture includes `src/wasm-admission.js` in its explicit
nonpublic asset allowlist and asserts a Rust-compiled `new Point()` guest
passes the new host's admission contract. The public host passed 69 Node
tests, 33 real Chromium scenarios and 15 release-policy tests, plus staged
browser verification. These are private CI integration checks and are not
authorization to disclose compiler bytes or deploy Pages.

## Bounded per-instance memory and noncooperative cancellation host

The source CI now pins the immutable public host `fb4a8032ef7eb3d3325222ed631c1b7db5cf3c9c` with
strict bounded guest Wasm memory admission: at most 16 x 64-KiB pages,
no unbounded/shared/imported memory or imported/local tables, and 1024
function maximum for admitted body and imports. Public host Node tests
(72) and real Chromium tests (35) include a noncooperative nested actor
infinite loop canceled by the parent. The private compiler's real
`new Point()` guest is now independently instantiated and checked to
export a fixed 64-KiB non-growable memory; the already existing
`admitGuestWasm` check also rejects disallowed memory structure.
This proves only the narrow compiler-backed guest subset, not general
AttoLang actor heaps, native stack or CPU budgets.

## Forced parent lifetime / browser CPU deadline cross-repo pin

The private compiler integration now pins public host ced47338040427e824728fc96ffeb5906982efe6. Its direct Chromium suite tests four nested noncooperative actor launches, forced parent termination, absence of late success, fresh independent recovery and an actual 450-ms wall-clock deadline. Node has 160 deterministic worker-task late-reply/cancellation/timeout race trials. Chromium target enumeration did not independently prove orphan-worker reclamation. The compiler remains privately staged; no public release is authorized.

## Page-owned supervisor and 110-run reclamation stress

Private compiler CI pins the exact public host `053dd8bff5dedcb6d41562f1198e526db0acc73e`. Its public source now owns actor worker handles on the page, transfers MessagePorts to the parent compiler runner and revokes child handles independently on parent Stop, timeout, failure or success. Public CI verifies 110 real four-actor cancellation trials (440 child handles, zero active at every boundary), 128 deterministic four-child fault trials and a fresh recovery execution. The private candidate includes both `src/actor-worker-supervisor.js` and `src/actor-worker-port.js` in its staged public IDE, and must prove actual Rust-compiled class/enum/actor execution against them. Browser Worker handle revocation is independently observed; OS process RSS reclamation remains unverified.

## Allocation, transfer, and supervisor quarantine fault matrix

The private compiler candidate now pins the exact public frontend
`2b66373c373e39c2a214dc31db05743409dbd28f`. At that head the browser runtime counts and closes children
after Worker/MessageChannel partial constructor failures, rejects duplicate
port transfers, catches timer/event-handler registration errors and refuses
actor supervisor reuse if any child Worker termination throws. The public
test matrix includes 256 deterministic four-actor terminal races, nine
real-browser child/channel/port-transfer negative scenarios, and 110
independent four-child Stop trials. The Rust compiler is exercised only in a
private ephemeral browser candidate; no private binary is published.

The combined candidate preserves the source-owned incarnation/sequence/cancellation regressions and the pinned public-frontend rehearsal. Prior individual receipts are historical; combined-head qualification is required.
