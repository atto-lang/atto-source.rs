# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `b1cbaef8d01900281dbb336eccfa02ffa4b3895c`.
Pinned source tree: `88fe82ca5848d22a7f51b956a39b25a3dea87e33`.

This source-only crate carries the checked nominal AST, type and ownership graph,
HTTP capability declarations, and validated source package graph resolver.
The LLVM backend has independent LLVM code generation and native runtime
lowering; this crate imports no Cranelift code generator, object writer, or JIT.

Changes from the pinned sources are limited to public visibility for the typed
frontend interface, extraction of the required lexer/source graph definitions,
removal of scalar backend-only linkage entry points, and provision of
`parse_file(&Path)` using the original bounded/no-follow reader and full
source Unicode control admission. Compiler-owned library source bytes are
verified against the pinned frontend and embedded from the canonical root
standard library tracked in `vendor/atto-stdlib/lock.json`.

| Upstream path | Git blob |
| --- | --- |
| `src/frontend/nominal.rs` | `e1f825ac19009a6a4d585ec881bf016d87794a55` |
| `src/frontend/nominal_borrow_audit.rs` | `9263ca3c62084dba93fc08d40e4b96512d72833d` |
| `src/frontend/nominal_http.rs` | `88b50f3581cbe6b8d713d41c87d560de0c82d55c` |
| `src/frontend/nominal_nio.rs` | `0d655d70b42d663b557b54e056010745268fbbb7` |
| `src/frontend/nominal_cli.rs` | `f29a74956aa3c4ac56c0fc3e4591402a0231b116` |
| `src/frontend/nominal_actor.rs` | `ac4655f43c6b7a157377638590ceb8b837ee8146` |
| `src/frontend/nominal_generics.rs` | `4f2687bafbad30d1afdefa2cde5a6fbb88ad37d9` |
| `src/frontend/nominal_mail.rs` | `b7730ca91e724f8aed1ffc7c23e8b154519a7f54` |
| `src/frontend/nominal_migration.rs` | `d190a55c9bfcebf8509df824d5eec92e6f3b93f0` |
| `src/frontend/nominal_migration_test.rs` | `0b8ceace31c63ab1f14284f1552c8b0ce9e557b1` |
| `src/frontend/nominal_enum.rs` | `bcfa63de520b7caee954654547a88f81d620fcf3` |
| `src/frontend/nominal_error.rs` | `8bc8e187025c4fc19cf90adcc5734dd4538242ee` |
| `src/frontend/nominal_targets.rs` | `01358d65d2aa15f5895054eb066c3428f7454e8f` |
| `src/frontend/nominal_stream.rs` | `0d6b2fc6edb149fc8d31e1e268cbd619207e8596` |
| `src/frontend/nominal_coverage.rs` | `fa73cbe2f935cf0c58cd249b7202a04be2d6151a` |
| `src/frontend/nominal_inverted.rs` | `5154c4c47bc2cb20be95996418237ca205e0c797` |
| `src/frontend/nominal_columns.rs` | `b45b0339e9669db01d8712c3a37c264bbe1eaf12` |
| `src/frontend/nominal_function.rs` | `135b7d095948c1bb9e1a46d6f68d68abb5966092` |
| `src/frontend/nominal_held.rs` | `dc978f89fee9b253579f8724c8b2025d0f96232a` |
| `src/frontend/nominal_alias.rs` | `6bb863a587551293c9bfda7e9ea49ae33cc0cbfa` |
| `src/frontend/nominal_thread.rs` | `583db8b725f4854bf1cc2bc40c5da6877878b9d6` |
| `src/frontend/nominal_inference.rs` | `833a64520d483d58428351cd39cd1888a5ac6fa8` |
| `src/frontend/nominal_purity.rs` | `62a0eb07ae8e36e0d1f345c6f8d82ad126a261da` |
| `src/frontend.rs` | `96e23787de31d98d27ad3f578f20682b86a1e593` |
| `src/quoted_source.rs` | `b98689d7cf5e4a7c55c3cb65b7fe98642640bbbe` |
| `src/functional_pipelines_core.rs` | `c6fb1b742c3a99fb578c75a8f87fb6cc512d423f` |
| `src/module_link.rs` | `bfccd8a3e3e3c0dbfa7e5249abe1eba9b477ee78` |
| `src/module_names.rs` | `2fe65986574be8fac7de8f8a3421b12702b7e256` |
| `src/main.rs` | `1b18ce4d6d8dc26c1ae48cb07938c0b2ba71ac9b` |
| `stdlib/core/budget_growth_v2.atto` | `c42b30cbd7c417a27d9aa95941c9a27e3a7e1a87` |
| `stdlib/core/html_text_width_v1.atto` | `9ca030338f9d1010929fddab60a0c927a11c7784` |
| `stdlib/core/utf8_width_v1.atto` | `32d92d04bc6b59f690e1852cfb8a58c9c8003472` |
| `stdlib/alloc/string.atto` | `e901c2ed5e21a5b0a3a0b591df3c2cf2a78b1acc` |
| `stdlib/std/json_text_object.atto` | `099efad36e53995887f1a1d95acc2e900b4351c5` |

The allocation String source matches atto-common-source `5eea9d7378d4d8d05a06d4413060a72c02e872f4`, SHA-256 `d195cf2965d8170206b0aa400a6a50fbc53d1dd9e4da16c8739f432aab9dae47`.

The JSON text object source matches atto-common-source `5eea9d7378d4d8d05a06d4413060a72c02e872f4`, SHA-256 `e7a64d0e2f6acce55df7e35a19a569ee7711e408a0811e5b89517e6d381f5fee`.

After synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:

    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift b1cbaef8d01900281dbb336eccfa02ffa4b3895c . --alloc-string-source 5eea9d7378d4d8d05a06d4413060a72c02e872f4 --json-text-source 5eea9d7378d4d8d05a06d4413060a72c02e872f4

Use the standalone Cargo manifest for graph and linker tests. This check does not assert that a backend emitted or executed native code.
