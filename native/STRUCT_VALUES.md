# Closed struct values in native Rust

Build and run the Linux object tests from the repository root with a checkout of [the shared fixture directory](https://github.com/atto-lang/atto-platform-conformance/tree/main/fixtures/virtual-construction-v1) alongside this repository.

```bash
cargo build --locked --manifest-path native/Cargo.toml --bin oresc
python3 -B native/tests/struct_values.py native/target/debug/oresc ../atto-platform-conformance/fixtures/virtual-construction-v1
native/target/debug/oresc guest.atto out.o
```

The default native build includes `struct-values`. The ordinary object driver selects it for a leading struct or attached member declaration in a bounded `.atto` unit. Comments and quoted text cannot select it. The explicit `--struct-values` command remains available. Use `--no-default-features` to build the scalar-only driver. Release, freestanding and analysis modes retain their existing admission rules.

The feature imports the existing Rust struct parser, overload checker and scalar lowering. It maps their checked values to the native MIR and Cranelift checked i64 path. Construction with parentheses selects one constructor. Braces construct by field order, including `A::make{}` for an empty owner. The compiler rejects missing fields and ambiguous overloads without switching paths.

The object exports `main` returning signed i64. The Linux test renames the symbol for a C observer so the process exit code cannot truncate the result. It requires Python 3, GNU objcopy and a C compiler. Checked overflow traps at runtime. This path supports bounded, file-local scalar values and rejects unsupported IR before object publication. It provides no aggregate ABI, heap identity, cross-module visibility or effect certificate.
