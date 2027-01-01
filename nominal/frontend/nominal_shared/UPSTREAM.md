# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `920625165702df27b0d31471512f7db087ff53de`.
Pinned source tree: `0c12e109ec84e4f4a9e90dab8461b2a16a6bc9d8`.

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
| `src/frontend/nominal.rs` | `8cf9c1c07da83eb220676ffc2fa56fc618d2c6f3` |
| `src/frontend/nominal_borrow_audit.rs` | `9263ca3c62084dba93fc08d40e4b96512d72833d` |
| `src/frontend/nominal_http.rs` | `e2513554ab8cf31f410badf16a058cebd26dd1d0` |
| `src/frontend/nominal_nio.rs` | `d54773f8114c6c1910bb6f57a36763ae15751199` |
| `src/frontend/nominal_cli.rs` | `5cfb39b2ee7c725654f20b3950ce5cbe403105c3` |
| `src/frontend/nominal_actor.rs` | `d8cedb5642e0eebe38a5180dcb786dff25ee997a` |
| `src/frontend/nominal_generics.rs` | `2c065d996997ccc669282134bb7ebee607002401` |
| `src/frontend/nominal_mail.rs` | `5e609e72353486d6f60cb50bfbcbf6054535170f` |
| `src/frontend/nominal_migration.rs` | `a786c3c4295bcc94ccede6e0bbca85eb428a9be8` |
| `src/frontend/nominal_migration_test.rs` | `b89a9bf6cffd577e2cef15832a6c70503ebb0c86` |
| `src/frontend/nominal_enum.rs` | `07610480be32b9cd65c5b1001ac4debf9a5a6be0` |
| `src/frontend/nominal_error.rs` | `625a5f0735fb23e5f4e77cdccd354cdb7a180fcd` |
| `src/frontend/nominal_targets.rs` | `1c7f641e88f9a76f09bec55baf763333f26b371f` |
| `src/frontend/nominal_stream.rs` | `4068b0c95f6eeb7bbfab2e04b2466e48782b6dee` |
| `src/frontend/nominal_coverage.rs` | `8655aad6e06a2f7e2f90c00930d13e785e7e0f06` |
| `src/frontend/nominal_inverted.rs` | `bde218699f841e359b9b31e716ac28862d4f0be2` |
| `src/frontend/nominal_columns.rs` | `b77b5d350344557143ba3cc988ac915e25df3f1b` |
| `src/frontend/nominal_function.rs` | `32e1362a786b2fd01fd6f18c43954b8abfad7b25` |
| `src/frontend/nominal_held.rs` | `5dd5b1dca212a204fa8490cb393821cba06d3b0d` |
| `src/frontend/nominal_alias.rs` | `ed9c631667d2e4df96cec196b2fdf11d56b17a65` |
| `src/frontend/nominal_arrow.rs` | `c45d80a7d056e06301dc9759d61b339b4a37c3ca` |
| `src/frontend/nominal_double.rs` | `88858cf2e575c35801a527391f57677dda3a6750` |
| `src/frontend/nominal_thread.rs` | `19ef55af54f5e9fc0b598aa26eb3d08b22348523` |
| `src/frontend/nominal_inference.rs` | `94a5085494739c96098a98d00bee047cdab8d13d` |
| `src/frontend/nominal_namespace.rs` | `c117a7b3a4aef571170e60ffefedf6bbb1113328` |
| `src/frontend/nominal_export.rs` | `f45ddff0f97e3ca5b7a4338f35c3da8dc40f726b` |
| `src/frontend/nominal_interface.rs` | `a30464874f14c1a8fcdb68e0fc3cd3f74773a691` |
| `src/frontend/nominal_purity.rs` | `58a29fe69a43d0d3f4ae473e4dae97d7d5e64441` |
| `src/frontend.rs` | `83fe77be0eb96a8c29225eb41bdd4efd5d2173c5` |
| `src/quoted_source.rs` | `b98689d7cf5e4a7c55c3cb65b7fe98642640bbbe` |
| `src/functional_pipelines_core.rs` | `425cd83ff75e3ece140d428dbc2ce6ee72f87e99` |
| `src/module_link.rs` | `904dd19901e99116de4342636a60b77896edc4ae` |
| `src/module_names.rs` | `9bb49f4f7ffeffce11a7725916f9603f8e7718e8` |
| `src/import_statement.rs` | `224fdd0d3d86b6dab355c3fad0c3f5200e6912e9` |
| `src/main.rs` | `e5a6cc49b6de264a23f53d0599d8e682368ee9b5` |
| `stdlib/core/budget_growth_v2.atto` | `c42b30cbd7c417a27d9aa95941c9a27e3a7e1a87` |
| `stdlib/core/html_text_width_v1.atto` | `9ca030338f9d1010929fddab60a0c927a11c7784` |
| `stdlib/core/utf8_width_v1.atto` | `32d92d04bc6b59f690e1852cfb8a58c9c8003472` |
| `stdlib/alloc/string.atto` | `8f7b0088fcce2ac05b0a3405db1eb48c67dcf2cf` |
| `stdlib/std/json_text_object.atto` | `e6c3ef61da8899b919d364d494e9bb70a10d84b2` |

The allocation String source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `dc3b21bf5d1e6feb30ef3a8c44f8d121f95d31889b2f75ff05da7e06b4856cf5`.

The JSON text object source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `516179782750b1966d66ec48f2fb07441a6537eb859a6c86dc24a3d060b3a731`.

After synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:

    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift 920625165702df27b0d31471512f7db087ff53de . --alloc-string-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f --json-text-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f

Use the standalone Cargo manifest for graph and linker tests. This check does not assert that a backend emitted or executed native code.
