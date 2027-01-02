# Typed actor entrypoints — first browser execution slice

Every concrete executable actor must declare exactly **one** private, sealed
`receive` entrypoint. That rule applies to ordinary and `serial` actors:

```atto
define serial actor Counter as
    receive(ActorMail<int> msg): void {
        // An ordinary actor-local method can be called here.
        return;
    }
end
```

`receive(ActorMail<T> mail)` is the only accepted spelling (decided
2026-12-31). A bare message such as `receive(msg: int)` or
`receive(int msg)` is an `E_TYPE` error. Read the message as `mail.value` and
its number as `mail.sequence`. The result is always `void`. Public or duplicate `receive` declarations are invalid.

## Actor kinds and current coverage

| Spelling | Frontend | Executable browser semantics |
| --- | --- | --- |
| `define actor` | Yes | Existing single-worker FIFO mailbox |
| `define serial actor` | Yes | Explicit serialized mailbox, one handler active |
| `define isoactor` | Recognized | `E_UNSUPPORTED`: isolation backend not proved |
| `define shared actor` | Recognized | `E_UNSUPPORTED`: shared state contract not proved |
| `define untrusted actor` | Recognized | `E_UNSUPPORTED`: sandbox policy not proved |

`serial actor` is **not** a new actor base class. It is a scheduling
modifier retained in the AST/typed IR and emitted in the browser
`atto.actor_modes` custom section: LEB128 actor count followed by a byte per
actor (0=default, 1=serial), indexed in `atto.actors` declaration order.
Consumers that do not implement other scheduling strategies may still execute
default actors serially; they must not silently enable parallel state mutation.

`ActorMail<int>` and `ActorMail<bool>` are executable. Tagged enum/ADT/object
payloads,
`match`-based dispatch, ownership transfer, bounded async send/admission
receipts, suspend/await retention, and parallel default actor dispatch require
subsequent compiler and host ABI work, and are **not claimed as implemented**.
An unrecognized or unsupported kind or payload must fail without a Wasm artifact.
On the compiled guest ABI, `ActorMail<bool>` accepts **only canonical i64 0/1**;
all actors reject negative mailbox sequence numbers. Invalid wire values trap
inside the guest before entering `receive`, even if the host is faulty.
Actor name/mode metadata is parsed with bounded canonical u32 LEB128 and must
not contain duplicate type names or extra bytes.

Do not treat browser single-worker execution as proof of native concurrency,
hard-real-time scheduling, isolation, or zero-copy actor messaging.

## Mainline reconciliation and verification obligations (2026-11-20)

This feature branch previously diverged from `main` by **317 commits**.
Merge commit `cac2b524c9b899e98b3947cd830ee23abd41942a`
reconciles the typed actor receive AST, checker and Wasm metadata with
current default branch `2cb5721722517cb472a61852810f9bdd9275d39e`
without replacing mainline actor persistence data, package/import/compiler
changes or the existing native and browser suites.

The resulting actor declaration preserves **two independent contracts**:
`ActorKind` (default/serial/isolated/shared/untrusted) and the pre-existing
`ActorPersistenceMode` (volatile/persistent/durable). The browser runtime
accepts only the two serially-executing kinds and fails closed for unproved
isolation. Persistence and durable modes are still checked separately and
must not be silently lowered to volatile execution. Checked signed-i64 booleans
and sequence validation still occur inside guest Wasm.

`tests/typed_receive_mainline_merge.rs` is a regression gate for actor
kind metadata, `ActorMail<T>`-only ingress, persistence identity, rejected
unproved isolation kinds and the one-receiver rule.
The existing executable guest corpus and `tests/conformance.mjs` remain
required as well.

**Current-head status: NOT_EXECUTED.** Prior 305-test/496-guest private
carrier green runs documented in this PR belong to much older source
trees, not the new merge commit or latest test addition. All inspected
current-head GitHub Actions jobs failed with **zero executed steps**, so
there is no compiler/runtime test verdict on this integration.
Keep draft and require exact-head Cargo, wasm32 build, guest conformance,
Chromium Worker E2E and cross-tenant negative evidence before Ready.

This PR provides typed receiver ingestion, **not** the full canonical
`Counter` actor with `on_start`, `using state.read/write`,
`critical-read`/`critical-write` and actor-state attachement. Those
semantics are tracked in atto-platform-conformance#114 and must be
reconciled with actor-state PRs #418 and #167.
## Supervisor admission in the browser frontend

The supervisor declaration is a parser preview. A valid block records the
strategy, restart count and rolling window on the supervisor AST.

```atto
define supervisor Workers as
    policy{
        strategy: #one_for_one,
        max_restarts: 3,
        within_ms: 10000
    }
    async on_start() -> void {
        await self.spawn_actor(Worker(), restart: #transient);
    }
end
```

Each field occurs once. A zero count disables retries and the window must
be positive. The frontend accepts restart symbols on direct
`self.spawn_actor` and `self.spawn_supervisor` calls in supervisor methods.
Parsing alone establishes no authority. Both compiler entry points reject
supervisor execution with `E_UNSUPPORTED` until the runtime can enforce
CONTROL ownership and recovery. This also applies to a supervisor without
a policy block. Full decision hooks and runtime recovery remain outstanding.

Run `cargo test --test supervisor_policy` for parser and admission coverage.
The Wasm conformance harness also checks that rejected declarations leave
the artifact buffer empty.
