# Nominal native LLVM graph pipeline

The Rust `atto-llvm` and `attoc-llvm` launchers accept an independently isolated
source pipeline for nominal program graphs:

The separately locked compiler manifest enables the graph planner while the
existing scalar-only manifest remains dependency-free and offline-buildable.
Both manifests build the same production CLI implementation.

```
cargo build --locked --manifest-path nominal-compiler/Cargo.toml --bin atto-llvm
export PATH="$PWD/nominal-compiler/target/debug:$PATH"
atto-llvm --check-nominal-source-v1 /absolute/path/main.atto
atto-llvm --emit-nominal-llvm-v1 /absolute/path/main.atto -o main.ll
clang -O2 -c -x ir main.ll -o main.o
```

For diagnostic builds, append `--sanitize-address` to IR emission and compile
with Clang `-fsanitize=address`. This explicitly marks the guest LLVM
functions for address instrumentation, while the shared C/C++ runtime can
independently use address and undefined-behavior checks.

Hosted HTTP linking uses the shared native source-supervisor runtime and its
versioned root and actor descriptor ABI. Synchronous nominal sources have an
ordinary compiled `main` entry. The existing scalar Rust and C++ LLVM entrypoints
retain their separate compiler paths.

The source checker is the source-only crate described in `UPSTREAM.md`. The
nominal control-flow planner constructs verified CLIF SSA as a transitional
intermediate representation. The independent `src/nominal_llvm_ir.rs` collector
verifies each function, translates SSA operations, block arguments, checked
integer overflow, call signatures, symbol references, and stack slots to LLVM
IR. LLVM/Clang then emits the target machine code. The pipeline has no
Cranelift object writer, native ISA selection, JIT invocation, or guest machine
code dependency.

The graph planner and descriptor emission were adapted from the same exact
source revision as the typed frontend, atto-source.cranelift
`221186a7b52d84bfe99f54588511b6f6289bd156` (tree
`9045fa5fe4d4ec60b1f0d58d2a17fe368752a113`), updated from the initial 435a83d extraction. Their original blobs are:
`920625165702df27b0d31471512f7db087ff53de` (tree
`0c12e109ec84e4f4a9e90dab8461b2a16a6bc9d8`), updated from the initial 435a83d extraction. Their original blobs are:

| Upstream file | Git blob |
| --- | --- |
| `src/nominal_native.rs` | `3e1c616c824c1d39e4ea9c036bd95cd2b11ed9bb` |
| `src/nominal_http_native.rs` | `dab80d00a740cdbbfa1b30006baa5c20fde0e404` |
| `src/nominal_http_program.rs` | `ff24d4eaa8bc1a24d2c6cb4575f4857d23774abc` |
| `src/nominal_cli_native.rs` | `d13286d129e0a44f658c75ec7a3316757aae2223` |
| `src/nominal_actor_native.rs` | `621be41939e66f305fe0ff0d76eab9b25eacc5ad` |
| `src/nominal_actor_v2_native.rs` | `b9b9785c8309c483e546c81900c3920ee2334a50` |
| `src/nominal_mail_native.rs` | `f60b9aa640daeb7ea20dcc86b98a2fae5b8ba439` |
| `src/nominal_nio_native.rs` | `436b982f521a90835d607f17ba77dd07cdc8ee66` |
| `src/nominal_control_native.rs` | `612763a52741540616256425e5326b01c9f6e990` |
`606d649df8ea20cea03991806c1a23487a6425e4` (tree
`f89c7184c4980d1b4311a116c84ba8880617858d`), updated from the initial 435a83d extraction. Their original blobs are:
`ab993042752782fc1a1b7e30043570fdfa03fad5` (tree
`58e7fb55f3392c568dcf2441d593c773da6e64ac`), updated from the initial 435a83d extraction. Their original blobs are:
`d8c5d85e4cdae9e87dda937c8a7b57939ddb857a` (tree
`b5ecf5f24517ce1a66acbabb00e34f649119c5b3`), updated from the initial 435a83d extraction. Their original blobs are:
`763019da035c3e3bff47d46101d87c8f723de39e` (tree
`94f6632272d747184bfa14ab37be93c615407550`), updated from the initial 435a83d extraction. Their original blobs are:
`47a438facb5a835ceee86b42f13f241a7410a6df` (tree
`789dcd26ae4434ad4e7c5a7611fdfd83819974cf`), updated from the initial 435a83d extraction. Their original blobs are:
`d6a014ca5b367412526efbb2d06ae385a4bd2280` (tree
`fd71cba8d9102556679bbda6a0e1dcc3958cd369`), updated from the initial 435a83d extraction. Their original blobs are:
`6219cc61283484b32694b1d9e5df86846df4127a` (tree
`c116db8471d7934cd4e02ed9ba0f77bfe0db9654`), updated from the initial 435a83d extraction. Their original blobs are:
`94d08c8567b0c97a91a52b13bf46e74a0c78da74` (tree
`8da3907e7c3ff949a5546446525ee5fa60e979c7`), updated from the initial 435a83d extraction. Their original blobs are:
`a9ce2402be26c265aba727fc563a0b372e06c5ec` (tree
`5b0b3b31472a25b785847247952c74f1aba3fd21`), updated from the initial 435a83d extraction. Their original blobs are:

| Upstream file | Git blob |
| --- | --- |
| `src/nominal_native.rs` | `60ff07eee43624983d7623248a0bf727deef4105` |
| `src/nominal_http_native.rs` | `6faed859e5862443713156550af09d6820a73620` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_cli_native.rs` | `9c0f78c8ccecaac3c00f7e044c5ffe3b6a2395e2` |
| `src/nominal_actor_native.rs` | `a2e64f82cea3f6bc12eb7bae6247f2c785b815e3` |
| `src/nominal_actor_v2_native.rs` | `65b517ffa505d6a2710694cbb7552a53d93f6724` |
| `src/nominal_mail_native.rs` | `a7545351817c74d63858fad401c3a0ec95dcb549` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_cli_native.rs` | `9c0f78c8ccecaac3c00f7e044c5ffe3b6a2395e2` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_cli_native.rs` | `9c0f78c8ccecaac3c00f7e044c5ffe3b6a2395e2` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_cli_native.rs` | `9c0f78c8ccecaac3c00f7e044c5ffe3b6a2395e2` |
| `src/nominal_http_program.rs` | `7159aa8e4294fd67b83acfa20721bf7f869d7d07` |
| `src/nominal_cli_native.rs` | `9c0f78c8ccecaac3c00f7e044c5ffe3b6a2395e2` |
| `src/nominal_actor_native.rs` | `a2e64f82cea3f6bc12eb7bae6247f2c785b815e3` |
| `src/nominal_actor_v2_native.rs` | `65b517ffa505d6a2710694cbb7552a53d93f6724` |
| `src/nominal_mail_native.rs` | `a7545351817c74d63858fad401c3a0ec95dcb549` |
| `src/nominal_nio_native.rs` | `436b982f521a90835d607f17ba77dd07cdc8ee66` |
| `src/nominal_mail_schema_native.rs` | `bad6b7941391ac0d32ae2e5cef07e74d42c01803` |
| `src/nominal_array_lifetime.rs` | `4feba58c61f2cd9e4a9032eb85db3a66f36e4de6` |
| `src/nominal_array_programs.rs` | `ba65c3a8a6c8c9552fb0381576f027426e53e865` |
| `src/nominal_array_lifetime.rs` | `3bd8ec23781482cc8d73b3cbde57c450b300a5bd` |
| `src/nominal_array_lifetime.rs` | `3bd8ec23781482cc8d73b3cbde57c450b300a5bd` |
| `src/nominal_array_lifetime.rs` | `3bd8ec23781482cc8d73b3cbde57c450b300a5bd` |
| `src/nominal_array_lifetime.rs` | `3bd8ec23781482cc8d73b3cbde57c450b300a5bd` |
| `src/nominal_array_lifetime.rs` | `3bd8ec23781482cc8d73b3cbde57c450b300a5bd` |
| `src/nominal_thread_native.rs` | `ce3d156b3782aa6dc7edbfad25d615096549b61e` |
| `src/http_actor_native.rs` (descriptor subsection) | `f364f643795bd850a495d44bbd079c591ac546f1` |

`upstream-delta/` records every local difference in the copied files, and
`tools/check_upstream_delta.py` (CTest `native_nominal_upstream_delta`) fails
on any other difference. `frontend/mod.rs`, `functional_pipelines.rs`, `lib.rs`
and `src/nominal_http_descriptor.rs` are assembled from excerpts and are not
covered by that check.

The LLVM collector replaces the object module, uses the graph library's own
verification, and publishes text IR through the normal compiler output staging.
Unsupported graph instructions or data relocations fail closed. A future
shared backend-neutral typed SSA layer can remove the transitional graph
library dependency without changing the source/ABI contract.
