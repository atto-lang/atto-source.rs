# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `0c9251a900f300c24287ad8d91c4f6804bd85802`.
Pinned source tree: `240f565e41cb3382cb1958c95fcbf2a0906fe7fb`.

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
| `src/frontend/nominal.rs` | `31b1c5d6872fecfc67e361d7ec7862a9ec544bb3` |
| `src/frontend/nominal_borrow_audit.rs` | `c2d780f5410ace00c6b1115aa2f992719af4fb7f` |
| `src/frontend/nominal_borrow_cells.rs` | `a9f9f3645029ad6d14fba0f0951a863364c1926f` |
| `src/frontend/nominal_borrow_cleanup.rs` | `6e675f8efb83996cb866371db7083065ecfa3411` |
| `src/frontend/nominal_http.rs` | `91b8cc1190179e28a39c6c69de831fcd95a98c7d` |
| `src/frontend/nominal_nio.rs` | `b8caf8179304c3ca30181a002b57c434a7a59e4b` |
| `src/frontend/nominal_cli.rs` | `4318be142fa083235b92e011c41f1c8fd3cdddeb` |
| `src/frontend/nominal_actor.rs` | `fc574364e3dab00e010d6e08af74ba8b672480e5` |
| `src/frontend/nominal_generics.rs` | `6e4cd9e2605d8637bd419dac61ec380224417db6` |
| `src/frontend/nominal_mail.rs` | `a4ae963850b16d371c752d640e177529a966e945` |
| `src/frontend/nominal_migration.rs` | `9bba17af22e277cb9720350b587911e5e1242c90` |
| `src/frontend/nominal_migration_test.rs` | `b0778b4628d2819face9fd9a72fc5c22eeab2c38` |
| `src/frontend/nominal_enum.rs` | `b3bb71caf72abe2fefb6372582aae29adff136e9` |
| `src/frontend/nominal_error.rs` | `2e24575b1ddba5ee6148a19bf899b189801b7d53` |
| `src/frontend/nominal_targets.rs` | `c05e5014ba94e13aedbd8ee092cb15245998b993` |
| `src/frontend/nominal_stream.rs` | `4068b0c95f6eeb7bbfab2e04b2466e48782b6dee` |
| `src/frontend/nominal_coverage.rs` | `9965a7ba69f7a6a2cb2bad7993b6425cd040c2d4` |
| `src/frontend/nominal_inverted.rs` | `509393f5dd89641006aa25421c006c02ddf122b8` |
| `src/frontend/nominal_columns.rs` | `e7e08f83657b849938ac77f4ba032bf56dcb07a4` |
| `src/frontend/nominal_function.rs` | `96e4646ae443ca8e8f9ac8609338d465305ba9e3` |
| `src/frontend/nominal_held.rs` | `58944822e929198300a4520bf51df5816d64b493` |
| `src/frontend/nominal_alias.rs` | `f5b00e36dab1219e554f85df10891ec6646e5fd4` |
| `src/frontend/nominal_arrow.rs` | `04f6425568b6352f51d011182f804b97c89e8965` |
| `src/frontend/nominal_double.rs` | `88858cf2e575c35801a527391f57677dda3a6750` |
| `src/frontend/nominal_thread.rs` | `06b6106818a20e28022c1bacbf98f479fa026f63` |
| `src/frontend/nominal_inference.rs` | `d4cec19729f959e4f84940fc448c9239e10c147f` |
| `src/frontend/nominal_namespace.rs` | `3789ce60ce1e7a09a3ca87f433f7e972ff8a18e7` |
| `src/frontend/nominal_export.rs` | `3034a4a4f3af2c4346146dd54830dd770a23bc56` |
| `src/frontend/nominal_interface.rs` | `0a27d54d79edced3ed7d2b36a54e220acbe0d611` |
| `src/frontend/nominal_liveness.rs` | `d6c58480fe9855b55fc1d7cc066508c18a4778f2` |
| `src/frontend/nominal_const.rs` | `9fed67a83b0bea4e0ed99a3eb3f6ee09527f52f1` |
| `src/frontend/nominal_pair.rs` | `9cc632361dd42dc2b68d5b49fe7dfff57248d30b` |
| `src/frontend/nominal_protocol.rs` | `8a02dd0e557f26d6106b1397cefc4f4ae3476985` |
| `src/frontend/nominal_messages.rs` | `dadbde387dddeeb53ccd55f620194ab3c27a31dd` |
| `src/frontend/nominal_extension.rs` | `4a05815649371b2ea31719b0a11a443d8d66ae87` |
| `src/frontend/nominal_names.rs` | `e759f32774a7fc57869e8e902abf726dd6ffd519` |
| `src/frontend/nominal_try.rs` | `dd2c423b33088eb7afd192ed171b5b073939db55` |
| `src/frontend/nominal_started.rs` | `d48262f8d04bb1a067d9c8883463f98cd7530b41` |
| `src/frontend/nominal_members.rs` | `f3f11ce25426b28a6c0974cbba39085643091c6f` |
| `src/frontend/nominal_waiting.rs` | `8d43dd891a6910bcad8b523dfe19468f2cb5a0fe` |
| `src/frontend/nominal_waits.rs` | `a3c519abc44139e4a1136d7f8a2776066401b3c7` |
| `src/frontend/nominal_sort.rs` | `d45e70a36e6bc7efdab5953cb2050225e2cec062` |
| `src/frontend/nominal_tuple.rs` | `2df7675721da033fb9c72ab9c873b3cf7ae532b9` |
| `src/frontend/nominal_future.rs` | `66f9089a96cf3eaae5a24c8b37ec45b255450257` |
| `src/frontend/nominal_messages_test.rs` | `649682ad84053bd3747518e277cc2972c08678d8` |
| `src/frontend/nominal_purity.rs` | `6a10e35056cc1513445aff9577c79d151725d325` |
| `src/frontend.rs` | `ae9f0044b1e4f1b86ae342c32ac7fc20ada03fdf` |
| `src/quoted_source.rs` | `b98689d7cf5e4a7c55c3cb65b7fe98642640bbbe` |
| `src/functional_pipelines_core.rs` | `425cd83ff75e3ece140d428dbc2ce6ee72f87e99` |
| `src/event_sourced_calls.rs` | `6260cbf26d6b907ebbd8caf1de46c621650e52ea` |
| `src/module_link.rs` | `0cce0838945ba738cf2a863b8de4f7fafb437c42` |
| `src/index_nominal_v1.rs` | `31fa3ad2077fbbc5887b9317e875804fc2bd7e53` |
| `src/index_declarations_v1.rs` | `3e2ec646105d5ac36a1cf256e0948b5ae2c82856` |
| `src/sha256.rs` | `4d47880390f0664ce99071d4db1e6d75fb6e3c0c` |
| `src/module_names.rs` | `bfae35029d024bc7a7e5b5afe81d72019230fdb0` |
| `src/shared_unit_table.rs` | `25bf6c5b5f7f5b6033b5c151d30f584175700bf9` |
| `src/import_statement.rs` | `224fdd0d3d86b6dab355c3fad0c3f5200e6912e9` |
| `src/main.rs` | `aafbacb8d78e0d9be787d41a337b1446804a5260` |
| `stdlib/core/budget_growth_v2.atto` | `c42b30cbd7c417a27d9aa95941c9a27e3a7e1a87` |
| `stdlib/core/html_text_width_v1.atto` | `9ca030338f9d1010929fddab60a0c927a11c7784` |
| `stdlib/core/utf8_width_v1.atto` | `32d92d04bc6b59f690e1852cfb8a58c9c8003472` |
| `stdlib/alloc/string.atto` | `8f7b0088fcce2ac05b0a3405db1eb48c67dcf2cf` |
| `stdlib/std/json_text_object.atto` | `e6c3ef61da8899b919d364d494e9bb70a10d84b2` |

The allocation String source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `dc3b21bf5d1e6feb30ef3a8c44f8d121f95d31889b2f75ff05da7e06b4856cf5`.

The JSON text object source matches atto-common-source `3b237f16d97e8b1c50db8bc9112689a3b8f62c6f`, SHA-256 `516179782750b1966d66ec48f2fb07441a6537eb859a6c86dc24a3d060b3a731`.

After synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:

    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift 0c9251a900f300c24287ad8d91c4f6804bd85802 . --alloc-string-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f --json-text-source 3b237f16d97e8b1c50db8bc9112689a3b8f62c6f

Use the standalone Cargo manifest for graph and linker tests. This check does not assert that a backend emitted or executed native code.
