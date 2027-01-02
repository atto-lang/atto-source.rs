# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `417930b1cce8bad6ed4ea5326a1d327dca85120a`.
Pinned source tree: `570563f0b8372c5d7207ebaa70c043e3a23b4b5b`.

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
| `src/frontend/nominal.rs` | `5687836c09a04a5f94636fa68e73a4535163dd5e` |
| `src/frontend/nominal_borrow_audit.rs` | `e14a97a4f1527a418340e773db9d05a6aaf26ce1` |
| `src/frontend/nominal_http.rs` | `f1c4a7873c21b7a300171ef9c28a244c76cec0e0` |
| `src/frontend/nominal_nio.rs` | `8644436d2c487c6aa0b3edbd9b5482275833a451` |
| `src/frontend/nominal_cli.rs` | `19b0c2ddd33fb95f51efc98339d089f3bcf1cae8` |
| `src/frontend/nominal_actor.rs` | `0b839cd4cb1967584eab48d6efd7f1618e7e62d4` |
| `src/frontend/nominal_generics.rs` | `3285840851dc4c1ba20ccd7fe346543683c5e71e` |
| `src/frontend/nominal_mail.rs` | `781e3c200ca9077c230ef7133408f131a71c1e7c` |
| `src/frontend/nominal_migration.rs` | `793676825ad1684ad0c9e09914cc1110dfb13fde` |
| `src/frontend/nominal_migration_test.rs` | `1d0fb6a75796ee27e9789a2942bc58babcff7d51` |
| `src/frontend/nominal_enum.rs` | `974c4d7c2b4784c226d5375b40cd793b5d29c2bd` |
| `src/frontend/nominal_error.rs` | `e5c5fe1c4c57f1f08d42e41b57911ed5597df145` |
| `src/frontend/nominal_targets.rs` | `8cc4a8b2c6eb517dcfa51f71d46f89a1451cfae9` |
| `src/frontend/nominal_stream.rs` | `4068b0c95f6eeb7bbfab2e04b2466e48782b6dee` |
| `src/frontend/nominal_coverage.rs` | `caf119623d7be1d55c3a77b252f010247dde57cc` |
| `src/frontend/nominal_inverted.rs` | `fbafefff866de7af2cb158e4447acaebfbfdac5c` |
| `src/frontend/nominal_columns.rs` | `76b1c6f5b7c779dbdd1e55e6636b286a63ea6a31` |
| `src/frontend/nominal_function.rs` | `de238e3674568090417ae5f6b43202447ec8a1d6` |
| `src/frontend/nominal_held.rs` | `a0d856445883a9296e3dca3582142b6913a73f60` |
| `src/frontend/nominal_alias.rs` | `f5b00e36dab1219e554f85df10891ec6646e5fd4` |
| `src/frontend/nominal_arrow.rs` | `090aa321686e1efb13c6b3d8fd4c23aabf927d62` |
| `src/frontend/nominal_double.rs` | `88858cf2e575c35801a527391f57677dda3a6750` |
| `src/frontend/nominal_thread.rs` | `6bfb9a45ba64402f120a03829fd7a6e13cba551d` |
| `src/frontend/nominal_inference.rs` | `b601247893fd6c66fb9369ba3afc5f07ad670810` |
| `src/frontend/nominal_namespace.rs` | `3789ce60ce1e7a09a3ca87f433f7e972ff8a18e7` |
| `src/frontend/nominal_export.rs` | `3034a4a4f3af2c4346146dd54830dd770a23bc56` |
| `src/frontend/nominal_interface.rs` | `65d41f896e9a55c41384348d9f2ddbf6fc91e625` |
| `src/frontend/nominal_liveness.rs` | `f2137757e2befda520d8a4f7c6267699c6a99ca4` |
| `src/frontend/nominal_const.rs` | `78d2d710b01dedcec257c7c23f388f2d67684df8` |
| `src/frontend/nominal_pair.rs` | `9cc632361dd42dc2b68d5b49fe7dfff57248d30b` |
| `src/frontend/nominal_protocol.rs` | `8a02dd0e557f26d6106b1397cefc4f4ae3476985` |
| `src/frontend/nominal_messages.rs` | `dadbde387dddeeb53ccd55f620194ab3c27a31dd` |
| `src/frontend/nominal_messages_test.rs` | `649682ad84053bd3747518e277cc2972c08678d8` |
| `src/frontend/nominal_purity.rs` | `bf104b2f3bfc6695dbc0406bf9a2396ad4f947c3` |
| `src/frontend.rs` | `bd18bb545b2b6cb82bc578bd835e0e8c2eee3dac` |
| `src/quoted_source.rs` | `b98689d7cf5e4a7c55c3cb65b7fe98642640bbbe` |
| `src/functional_pipelines_core.rs` | `425cd83ff75e3ece140d428dbc2ce6ee72f87e99` |
| `src/module_link.rs` | `2be620297ee2fb26ec2e749275cac07c35bd5220` |
| `src/module_names.rs` | `9bb49f4f7ffeffce11a7725916f9603f8e7718e8` |
| `src/shared_unit_table.rs` | `25bf6c5b5f7f5b6033b5c151d30f584175700bf9` |
| `src/import_statement.rs` | `224fdd0d3d86b6dab355c3fad0c3f5200e6912e9` |
| `src/main.rs` | `737677b5ce97c8532ca140f2a18bd49f08b234bb` |
| `stdlib/core/budget_growth_v2.atto` | `c42b30cbd7c417a27d9aa95941c9a27e3a7e1a87` |
| `stdlib/core/html_text_width_v1.atto` | `9ca030338f9d1010929fddab60a0c927a11c7784` |
| `stdlib/core/utf8_width_v1.atto` | `32d92d04bc6b59f690e1852cfb8a58c9c8003472` |
| `stdlib/alloc/string.atto` | `8f7b0088fcce2ac05b0a3405db1eb48c67dcf2cf` |
| `stdlib/std/json_text_object.atto` | `e6c3ef61da8899b919d364d494e9bb70a10d84b2` |
| `src/frontend/nominal_extension.rs` | `4a05815649371b2ea31719b0a11a443d8d66ae87` |
| `src/frontend/nominal_names.rs` | `05a247a5712ce96af58f8e006a38adc3f9617a7d` |
| `src/frontend/nominal_borrow_cells.rs` | `ca44ae5380d4bdde56e579ce3cab9b328e354067` |

The allocation String source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `dc3b21bf5d1e6feb30ef3a8c44f8d121f95d31889b2f75ff05da7e06b4856cf5`.

The JSON text object source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `516179782750b1966d66ec48f2fb07441a6537eb859a6c86dc24a3d060b3a731`.

After synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:

    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift 417930b1cce8bad6ed4ea5326a1d327dca85120a . --alloc-string-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f --json-text-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f

Use the standalone Cargo manifest for graph and linker tests. This check does not assert that a backend emitted or executed native code.
