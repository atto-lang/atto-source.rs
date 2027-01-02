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

`--check` also writes the facts that
[atto-index](https://github.com/atto-lang/atto-index.rs/blob/main/docs/FACTS_V1.md)
asks every compiler for. It compiles nothing:

```
atto-llvm --check src/main.atto --index NEW_FILE --index-unit src/main.atto [--compiler-git-sha SHA]
ATTOC=/path/to/atto-llvm atto-index update .
```

The exit status is 0 with facts, 1 for a program that is refused (the file then
holds one record that says why) and 2 when no file is written. NEW_FILE must not
exist. The exporter is `index_nominal_v1.rs` of atto-source.cranelift, so both
compilers give the same rows for a program at the same revision; only the
compiler name and version in the first record differ.

Counters for atto-coverage and atto-profiler are compiled into an object, and the
map names them:

```
atto-llvm --emit-coverage-nominal-object-v1 source.atto UNIT new-map.json -o guest.o
atto-llvm --emit-profile-nominal-object-v1 source.atto UNIT new-map.json -o guest.o
```

The first exports `atto_cov_counters_v1`, one 64-bit counter for each site, and the
second `atto_prof_calls_v1`, three for each function (entered, returned, failed).
Both count atomically and stop at a limit instead of wrapping. Keys, positions and
hits are those of atto-source.cranelift and atto-source.rs. The command first
proves that the program without its counters is the ordinary one. It takes one
source without imports and refuses what has no counter yet with
`E_COVERAGE_UNSUPPORTED`; the profiler also refuses actors.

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
`ab5492a5fc0db39d773a9560ce8cf70c8baaa37c` (tree
`d5e8fd261677d52246c57a0f319defbd6dacc02e`), updated from the initial 435a83d extraction. Their original blobs are:

| Upstream file | Git blob |
| --- | --- |
| `src/nominal_native.rs` | `2bd936c0990b83b4929ce682a1eb0442962af1f7` |
| `src/nominal_http_native.rs` | `f3a77ce0dd90df18664c377f93f574bf01e5cc63` |
| `src/nominal_http_program.rs` | `61f2320fe14906d45a781f21b21520b076026d08` |
| `src/nominal_cli_native.rs` | `97438128b8934bf49d67cdcf04d63483fb6e11ab` |
| `src/nominal_actor_native.rs` | `0e18885b4e27dc332cffb939c6460d721bef8d2d` |
| `src/nominal_actor_v2_native.rs` | `d37df449d338427fbdc1dbd275181435ab95d057` |
| `src/nominal_mail_native.rs` | `6af2d152ba7a78157b8af8167965ab92d640be77` |
| `src/nominal_nio_native.rs` | `fcbd26cdeb4b56f0589ae91af72a0cd9f2166dc5` |
| `src/nominal_control_native.rs` | `a6796dc5b1abb800ebf252fd4352f870b496321c` |
| `src/nominal_mail_schema_native.rs` | `bad6b7941391ac0d32ae2e5cef07e74d42c01803` |
| `src/nominal_array_lifetime.rs` | `a4a498255ecb546db2f544bb1d9c5c1940e1afe5` |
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
