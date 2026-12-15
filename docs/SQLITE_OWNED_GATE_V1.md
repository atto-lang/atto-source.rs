# SQLite owner admission candidate

Host-only gate for [atto-common-source #289](https://github.com/atto-lang/atto-common-source/pull/289) and [atto-db #45](https://github.com/atto-lang/atto-db/pull/45). Uses trusted runtime owner identity and per-handle issuer, one outstanding transport ticket, cancellation without early credit reuse, replay/stale rejection, and irreversible retirement. No SQLite linkage, guest import, parser admission, authenticated transport, or persistent actor implementation is enabled. Trusted callers must perform durable operation admission, actual receipt verification, atomic settlement and transport retirement. The standalone Rust tests are authored but require execution; no Rust toolchain was available in the local environment.

Run `rustc --edition=2021 --test src/sqlite_owned_gate_v1.rs -o /tmp/sqlite-owned-gate && /tmp/sqlite-owned-gate` and the normal compiler suite. Do not count host tests as compiled guest evidence.

## Opt-in native provider mutation binding

`src/sqlite_fenced_host_v1.rs` links the public atto-db native C provider at 72a78b82f57f25788572b9ed740622c277ff281b. The default browser compiler is unchanged; the `sqlite-native-host-v1` feature exposes this module only for 64-bit Linux, with the pinned `libatto_sqlite_host.a` and system SQLite supplied at link time. Source CI separately compiles the exact Rust file and canonical C provider. Non-Send/non-Sync handle, bounded UTF-8 and payload validation, typed gate/store results, strict incarnation takeover and idempotent close are explicit. Trusted host authenticates owner and path, allocates unique IDs and dispatches potentially blocking calls. No guest imports, async transport, JNI, native-image, or scheduler integration claimed. C enum ABI is the normal 64-bit Linux C int profile; no short-enum flags. The verification compares status/version/sequence across actual SQLite mutations. Exact host CI pending.

## Authenticated synchronous transport

The opt-in native feature now also links OpenSSL libcrypto and the canonical sqlite_receipt_auth.c. sync_once bounds input, exposes only immutable scoped event bytes to a trusted transport callback, checks the canonical authenticated receipt through the C gate, and drains the ticket on absence, rejection or unwind. This contract requires the callback to conclusively retire transport before returning or unwinding; it is not an async or detached callback, and host authentication/key provisioning remain external. No guest or scheduler claim. Tests use native signing only as a test oracle, not as guest authority.
