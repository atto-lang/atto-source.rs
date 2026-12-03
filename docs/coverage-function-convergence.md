# Full coverage convergence against function coverage (ATTO-101)

Status: design and executable reference only, not a compiler integration, approved ABI or G8 certification. Main baseline 13c7d37f86d90a676cd628f1bff3000b46df04b1; candidate parent 694b79a8195fef875eb67956cc8a31619120d6d0.

Current main already has `--coverage=functions`, scalar-only admission, i32 counters with read-only `__atto_cov_fn_N` getters, and `atto.coverage.functions.v1` metadata. Preserve that profile and disabled output. The full candidate uses typed IR i64 counters and a canonical rank; its existing mutable `__atto_cov_N` exports differ from main. Collector atto-lang/atto-coverage.rs#36 already has a function-only/legacy bridge. Do not overwrite it or mix these profiles.

Proposed full-site getter namespace `__atto_cov_site_N`, () -> i64, dense canonical ranks, private counter globals; no mutable full-site export. Negotiate a separately versioned profile and exact map/artifact/manifest binding with the collector before switching emission; existing legacy fixtures remain explicitly legacy. Observed counts are not proof of successful operations or of completeness. Saturation is a lower bound. No claim of atomic multi-instance aggregation.

## Reconciliation order

1. Retain main's function-mode dispatch and validation, linked-source index admission, alternate emitter restrictions and diagnostic-only rejected facts. Add explicit full mode (never infer it from a map or function flag). Validate logical unit identity and distinct sidecars before publishing.
2. Preserve main checker ownership, index visitation, body signatures and diagnostic behavior; resolve full-mode counter insertion and cleanup paths against current typed IR. Do not silently skip unsupported obligations. Keep disabled artifact byte identity and the function-only profile unchanged.
3. Separate counter storage and export layout by profile. In full mode canonicalize both global get/set and getter indices; preserve existing actor/runtime/global slots, helper/function indices, custom sections, and size limits. Reject malformed emission plans rather than emitting a map. Do not infer that actor-state or asynchronous profiles are supported by the scalar pilot.
4. Preserve index exporter rejection semantics and exact function/statement keys; bind map and facts to actual emitted artifact and manifest. Do not treat operator-supplied tree or manifest as verified membership.
5. Coordinate collector #36 for explicit profile selection, strict export/type/inventory verification and exact binding. Never interpret the proposed site getter profile as function-entry or legacy mutable globals.

## Evidence and acceptance

Run `node formal/coverage-readonly-ordinals.mjs`: synthetic Wasm only, 24 permutations × 4 base offsets, repeated observation and execution, neighboring globals, four negative controls for get/set/getter mapping and writable exports. Local Node 22.16.0: 96 reference modules, 4/4 controls rejected; exact blob 7ac718338ddd69c097565f1cc5cab6cd0ba29f3b. This does not test saturation, actual compiler emission, collector or runtime.

Required before qualification: actual Rust build/tests; disabled byte identity; current main function-only compatibility; full-mode real guest/index/map agreement; malformed inputs and profile-mixing rejection; independent inspection of retained probes; saturation, lifecycle and runtime-profile tests; exact-tree executed CI and normal review. Full current-main conflict resolution remains outstanding.
