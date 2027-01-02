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
`417930b1cce8bad6ed4ea5326a1d327dca85120a` (tree
`570563f0b8372c5d7207ebaa70c043e3a23b4b5b`), updated from the initial 435a83d extraction. Their original blobs are:
`920625165702df27b0d31471512f7db087ff53de` (tree
`0c12e109ec84e4f4a9e90dab8461b2a16a6bc9d8`), updated from the initial 435a83d extraction. Their original blobs are:

| Upstream file | Git blob |
| --- | --- |
| `src/nominal_native.rs` | `44f5f12113c5258f67fcb4c97b73054a023644e6` |
| `src/nominal_http_native.rs` | `9f1f370bf81bf412b5d58aba0015ade007646d0a` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_actor_native.rs` | `65cda02d7f47621697c5d233dbcd8282ea97a1a5` |
| `src/nominal_actor_v2_native.rs` | `4da9be269ab0e1089d8ca20358c389005a374697` |
| `src/nominal_mail_native.rs` | `03d1c85c76f639d676192f22e3ce5191dca48822` |
| `src/nominal_nio_native.rs` | `616ef5072a6ec0b67a279dab00525fa59d5eddb9` |
| `src/nominal_control_native.rs` | `6cea95aaeb3d20cb98085441e61d59febb8e7223` |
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
| `src/nominal_native.rs` | `44f5f12113c5258f67fcb4c97b73054a023644e6` |
| `src/nominal_http_native.rs` | `9f1f370bf81bf412b5d58aba0015ade007646d0a` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_actor_native.rs` | `65cda02d7f47621697c5d233dbcd8282ea97a1a5` |
| `src/nominal_actor_v2_native.rs` | `4da9be269ab0e1089d8ca20358c389005a374697` |
| `src/nominal_mail_native.rs` | `03d1c85c76f639d676192f22e3ce5191dca48822` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_http_program.rs` | `591279f99b973398f386a5bd1aa8782594d23366` |
| `src/nominal_cli_native.rs` | `35acdb45ef43b77e1e627b015cdbf1b037e043f8` |
| `src/nominal_actor_native.rs` | `65cda02d7f47621697c5d233dbcd8282ea97a1a5` |
| `src/nominal_actor_v2_native.rs` | `4da9be269ab0e1089d8ca20358c389005a374697` |
| `src/nominal_mail_native.rs` | `03d1c85c76f639d676192f22e3ce5191dca48822` |
| `src/nominal_nio_native.rs` | `616ef5072a6ec0b67a279dab00525fa59d5eddb9` |
| `src/nominal_mail_schema_native.rs` | `bad6b7941391ac0d32ae2e5cef07e74d42c01803` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
| `src/nominal_array_programs.rs` | `ba65c3a8a6c8c9552fb0381576f027426e53e865` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
| `src/nominal_array_lifetime.rs` | `ea5c9cb338ab06f19826f5ef371e5b344691e935` |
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
