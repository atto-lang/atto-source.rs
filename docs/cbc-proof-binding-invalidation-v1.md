# CBC proof identity and reverse invalidation v1 — draft
Scope: CBC06, CBC09, CBC11, CBC14 and CBC19. No production compiler or guest execution. Canonical coordination: atto-spec #631, atto-platform-conformance #1826.

## Binding
The affine checker accepts a trusted expected VC, not an untrusted certificate's proposed theorem. SHA-256 binds a domain-separated ordered JSON array of version, theory, obligation ID, variable order, assumptions, goal, expected semantic snapshot digest, compiler digest, checker digest, target and sorted unique dependency ID/digest pairs. The evidence envelope contains only version, binding digest and evidence; each proof or counterexample is rechecked. UNKNOWN is never proof. Equality of digests alone does not authenticate expected context, checker binary, complete dependencies or actual compiler output. Production callers must independently establish these inputs. No package-signature or persistent-cache authorization is implied.

Transport candidate: canonical UTF-8 JSON, at most 65,536 bytes, exact envelope fields and fixed key order; malformed bytes, duplicate keys, noncanonical spelling and extra fields rejected by bounded decoding and canonical round trip after shape/affine checks. This is a closed reference profile, not a generic JSON protocol or a formal bound on all parser resource use.

## Invalidation
For validated old and new snapshots, mark additions, deletions, changed semantic digests and changed dependency edges. Return the reverse-reachability closure of that seed set across the union of old and new edges. Cycles terminate by visited-set semantics; missing dependencies, duplicate IDs and malformed snapshots fail rather than producing an empty safe set. Bounds: 256 nodes per snapshot, 256 dependencies per node. A graph omission or stale expected context is outside the model; actual compiler integration must validate graph completeness, include external assumptions, maintain transactionality and independently invalidate target/toolchain changes.

## Executed reference evidence
Node v22.16.0 local run: four binding test groups passed (8 context/VC changes, 10 malformed transport cases, 5 invalid dependency lists, and proof/counterexample/unknown/forged-evidence controls). Three graph test groups passed: all 4,096 directed four-node graphs excluding self-edges x 16 changed-node subsets = 65,536 comparisons with independent Floyd-Warshall reachability; 5 graph-edit controls and 6 malformed snapshot controls. This is bounded model testing, not unbounded compiler proof. All four new blobs matched locally executed bytes:
- formal/cbc-affine-binding-v1.mjs 5e8dac5bad6d5c8bcccc970f07fc1def41118380
- tests/cbc-affine-binding-v1.test.mjs 4f0eb12e306399c87e5bdd0b278c2cc73e8c2b72
- formal/cbc-proof-invalidation-v1.mjs c56dedfe03939c9b8ae65fd969d04afaa858abde
- tests/cbc-proof-invalidation-v1.test.mjs c416030a11119245ff0493853f3ca771c3731366
Underlying affine checker tested at blob dda02ea71a445a18ccdd0a8e9f983a42b8ca8449. Reproduce on conformance draft: node --test tests/cbc-affine-binding-v1.test.mjs tests/cbc-proof-invalidation-v1.test.mjs. No exact-head Actions result or backend parity claim.

Rust: derive trusted VC from #516 typed callable path and use existing incremental semantic fingerprints; include panic/effect/ownership dependencies and native/Wasm target separation. Recheck proof on reuse; do not suppress existing guards on cache lookup alone. Implementation pending.
