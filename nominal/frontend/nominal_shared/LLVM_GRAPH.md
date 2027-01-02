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
`f4d868fb055aa07b8e1265b8062d40480f181dbc` (tree
`a806cb0e9520d401f559ac5c84dab576f09d1f05`), updated from the initial 435a83d extraction. Their original blobs are:

| Upstream file | Git blob |
| --- | --- |
| `src/nominal_native.rs` | `3f4539569b1be5b7f1445f9b293364f7992a7c1b` |
| `src/nominal_http_native.rs` | `f3a77ce0dd90df18664c377f93f574bf01e5cc63` |
| `src/nominal_http_program.rs` | `d1c2587ee72487327e0df9a95ebf865f0b6f6dd9` |
| `src/nominal_cli_native.rs` | `d383aa5ddc1b8baeb84bf2033f3d49b74aa2a622` |
| `src/nominal_actor_native.rs` | `0e18885b4e27dc332cffb939c6460d721bef8d2d` |
| `src/nominal_actor_v2_native.rs` | `f22e9a9ff5c2842d318e74c3edbbf8247c7797b9` |
| `src/nominal_mail_native.rs` | `6af2d152ba7a78157b8af8167965ab92d640be77` |
| `src/nominal_nio_native.rs` | `b754276902f44ef97bb1633a7fe50955ffe73291` |
| `src/nominal_control_native.rs` | `a6796dc5b1abb800ebf252fd4352f870b496321c` |
| `src/nominal_mail_schema_native.rs` | `bad6b7941391ac0d32ae2e5cef07e74d42c01803` |
| `src/nominal_array_lifetime.rs` | `ff860214419ac99a5d5a27b515a69a809ccf71f8` |
| `src/nominal_array_programs.rs` | `ba65c3a8a6c8c9552fb0381576f027426e53e865` |
| `src/nominal_thread_native.rs` | `936259f7affc3bf0e57662b3f636ef114dd76207` |
| `src/http_actor_native.rs` (descriptor subsection) | `c87319c161b43c5ae2945bf0675d3ae52e004169` |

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
