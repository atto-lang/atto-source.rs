# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `f4d868fb055aa07b8e1265b8062d40480f181dbc`.
Pinned source tree: `a806cb0e9520d401f559ac5c84dab576f09d1f05`.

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
| `src/frontend/nominal.rs` | `cbea452a999730a2b39e81583828778afe9e1ee8` |
| `src/frontend/nominal_borrow_audit.rs` | `e14a97a4f1527a418340e773db9d05a6aaf26ce1` |
| `src/frontend/nominal_borrow_cells.rs` | `ca44ae5380d4bdde56e579ce3cab9b328e354067` |
| `src/frontend/nominal_http.rs` | `f1c4a7873c21b7a300171ef9c28a244c76cec0e0` |
| `src/frontend/nominal_nio.rs` | `0d05e858b2e4748f0f9d5d418b95cf164a09b397` |
| `src/frontend/nominal_cli.rs` | `21baa4ab03c184200905354a8e68911423e0acd6` |
| `src/frontend/nominal_actor.rs` | `a5270a3e60cf4fb9c11e6d8d3c60ad97e5dfcb45` |
| `src/frontend/nominal_generics.rs` | `ff22e5488ba4feff25af5c9d8990be223cc8589c` |
| `src/frontend/nominal_mail.rs` | `4fa30f16b8c247e7593165381116354e27b214e1` |
| `src/frontend/nominal_migration.rs` | `e9139f39541054dd651d8824a99e260b5c11f35f` |
| `src/frontend/nominal_migration_test.rs` | `4bef957675fdb7c3db0f805874f7004e6e48e6f3` |
| `src/frontend/nominal_enum.rs` | `1c9ecce050285f01a216fab73c608ad4d1b028a8` |
| `src/frontend/nominal_error.rs` | `8208630404a264bf6318c69c6579f1df7ada24b9` |
| `src/frontend/nominal_targets.rs` | `6c01e4e1aaf48b78a9ca3a4c39fbb62380e4538e` |
| `src/frontend/nominal_stream.rs` | `4068b0c95f6eeb7bbfab2e04b2466e48782b6dee` |
| `src/frontend/nominal_coverage.rs` | `54ddd0cde73a53b6126073b3f29e4bf25480e3e0` |
| `src/frontend/nominal_inverted.rs` | `fbafefff866de7af2cb158e4447acaebfbfdac5c` |
| `src/frontend/nominal_columns.rs` | `76b1c6f5b7c779dbdd1e55e6636b286a63ea6a31` |
| `src/frontend/nominal_function.rs` | `37908e4de8ff09bb905e4ae5a6ff885ffe20a75c` |
| `src/frontend/nominal_held.rs` | `1b1e3fa52c494ab2e871d16a0e68683f072962ae` |
| `src/frontend/nominal_alias.rs` | `f5b00e36dab1219e554f85df10891ec6646e5fd4` |
| `src/frontend/nominal_arrow.rs` | `090aa321686e1efb13c6b3d8fd4c23aabf927d62` |
| `src/frontend/nominal_double.rs` | `88858cf2e575c35801a527391f57677dda3a6750` |
| `src/frontend/nominal_thread.rs` | `06b6106818a20e28022c1bacbf98f479fa026f63` |
| `src/frontend/nominal_inference.rs` | `a93bc8b80b5d7ea038c3f41c80fc32edb2104487` |
| `src/frontend/nominal_namespace.rs` | `3789ce60ce1e7a09a3ca87f433f7e972ff8a18e7` |
| `src/frontend/nominal_export.rs` | `3034a4a4f3af2c4346146dd54830dd770a23bc56` |
| `src/frontend/nominal_interface.rs` | `e948b9e466d35ab54f8abfa06674a277fca10f36` |
| `src/frontend/nominal_liveness.rs` | `f2137757e2befda520d8a4f7c6267699c6a99ca4` |
| `src/frontend/nominal_const.rs` | `9fed67a83b0bea4e0ed99a3eb3f6ee09527f52f1` |
| `src/frontend/nominal_pair.rs` | `9cc632361dd42dc2b68d5b49fe7dfff57248d30b` |
| `src/frontend/nominal_protocol.rs` | `8a02dd0e557f26d6106b1397cefc4f4ae3476985` |
| `src/frontend/nominal_messages.rs` | `dadbde387dddeeb53ccd55f620194ab3c27a31dd` |
| `src/frontend/nominal_extension.rs` | `4a05815649371b2ea31719b0a11a443d8d66ae87` |
| `src/frontend/nominal_names.rs` | `f730d3690fa53448b2f60f34731c3ea70ff76f82` |
| `src/frontend/nominal_messages_test.rs` | `649682ad84053bd3747518e277cc2972c08678d8` |
| `src/frontend/nominal_purity.rs` | `6bc55bf07c73faa2e8a0053a100b5422d9687a11` |
| `src/frontend.rs` | `1b79e203ab9085164e447a3cd8aec01e1578e16f` |
| `src/quoted_source.rs` | `b98689d7cf5e4a7c55c3cb65b7fe98642640bbbe` |
| `src/functional_pipelines_core.rs` | `425cd83ff75e3ece140d428dbc2ce6ee72f87e99` |
| `src/module_link.rs` | `822aa813aef31157010eaecbfbe76c440e677c2f` |
| `src/module_names.rs` | `bfae35029d024bc7a7e5b5afe81d72019230fdb0` |
| `src/shared_unit_table.rs` | `25bf6c5b5f7f5b6033b5c151d30f584175700bf9` |
| `src/import_statement.rs` | `224fdd0d3d86b6dab355c3fad0c3f5200e6912e9` |
| `src/main.rs` | `31097db9c7794f2670b04045b172273e86e154ee` |
| `stdlib/core/budget_growth_v2.atto` | `c42b30cbd7c417a27d9aa95941c9a27e3a7e1a87` |
| `stdlib/core/html_text_width_v1.atto` | `9ca030338f9d1010929fddab60a0c927a11c7784` |
| `stdlib/core/utf8_width_v1.atto` | `32d92d04bc6b59f690e1852cfb8a58c9c8003472` |
| `stdlib/alloc/string.atto` | `8f7b0088fcce2ac05b0a3405db1eb48c67dcf2cf` |
| `stdlib/std/json_text_object.atto` | `e6c3ef61da8899b919d364d494e9bb70a10d84b2` |

The allocation String source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `dc3b21bf5d1e6feb30ef3a8c44f8d121f95d31889b2f75ff05da7e06b4856cf5`.

The JSON text object source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `516179782750b1966d66ec48f2fb07441a6537eb859a6c86dc24a3d060b3a731`.

After synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:

    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift f4d868fb055aa07b8e1265b8062d40480f181dbc . --alloc-string-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f --json-text-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f

Use the standalone Cargo manifest for graph and linker tests. This check does not assert that a backend emitted or executed native code.
