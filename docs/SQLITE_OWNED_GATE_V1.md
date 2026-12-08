# SQLite owner admission candidate

Host-only gate for [atto-common-source #289](https://github.com/atto-lang/atto-common-source/pull/289) and [atto-db #45](https://github.com/atto-lang/atto-db/pull/45). Uses trusted runtime owner identity and per-handle issuer, one outstanding transport ticket, cancellation without early credit reuse, replay/stale rejection, and irreversible retirement. No SQLite linkage, guest import, parser admission, authenticated transport, or persistent actor implementation is enabled. Trusted callers must perform durable operation admission, actual receipt verification, atomic settlement and transport retirement. The standalone Rust tests are authored but require execution; no Rust toolchain was available in the local environment.

Run `rustc --edition=2021 --test src/sqlite_owned_gate_v1.rs -o /tmp/sqlite-owned-gate && /tmp/sqlite-owned-gate` and the normal compiler suite. Do not count host tests as compiled guest evidence.
