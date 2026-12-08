# Oreslang Rust compiler

Independent Oreslang frontend, MIR and native code generation with Cranelift; neither LLVM nor GraalVM is a dependency.

This implementation deliberately begins with a **narrow executable subset**, not a claim of language completeness. A zero-argument static function returning an int64 arithmetic expression is tokenized with Logos, parsed into an AST, validated/lowered to MIR, and compiled by Cranelift to a native object file.

Quick start:

    cargo test
    cargo run --bin attoc -- examples/answer.ores target/answer.o
    cc target/answer.o examples/driver.c -o target/answer
    ./target/answer

Long-term choices: Rowan lossless CST, Salsa incremental query engine, owned Oreslang HIR/MIR, Cranelift native AOT/JIT. See docs/ARCHITECTURE.md.

The prototype currently accepts both the braced and as/end spellings for a static function. Its grammar and integer-overflow semantics need reconciliation against the Java and LLVM Oreslang language specification before broad use.

## Rust-only tooling policy (no Python)

**Python is prohibited in this organization.** Do not add, maintain, invoke, generate, or require Python code or Python-based scripts, helpers, tests, code generators, build utilities, automation, CI steps, notebooks, or runtime dependencies. This includes `.py`, `.pyi`, `.ipynb`, `python` / `python3` commands, `pip`, `uv`, `poetry`, `pytest`, and Python GitHub Actions setup steps.

Implement tooling previously written in Python in **Rust** instead. Preserve behavior and test coverage while migrating; use `cargo fmt`, `cargo clippy`, and `cargo test` for Rust code. Existing Python must be inventoried and ported, not merely deleted if it implements required behavior. Changes introducing Python must be rejected in review and CI. References discussing the prohibition are allowed in documentation; they are not an authorization to execute Python.

This rule applies across all repositories, including compiler backends, examples, benchmarks, workflows, and documentation. Language implementations written in Java, LLVM/other native languages, .NET, etc. remain in their existing implementation languages; **the Python-to-Rust mandate applies to Python tooling and Python implementations**.

## Build profiles

The compiler accepts `--release`, `--strict-aot`, and `--hard-rt` as mutually
exclusive selectors, plus orthogonal `--freestanding`.

The current scalar subset contains no runtime reflection, heap/GC, dynamic dispatch,
dynamic code loading, blocking I/O, or loops. Release-or-stronger compilation performs
a semantic call-graph reachability pass before Cranelift and removes unreachable private
functions. Strict AOT uses the same closed world and emits only native object code.

Hard-RT admission is intentionally fail-closed: the compiler now proves a bounded,
acyclic call graph as a precondition, but rejects the final `--hard-rt` request until
target-specific WCET/deadline evidence is implemented. It does not relabel “native AOT”
as a hard-real-time proof.


## Native routine source-ID candidate (forward port of #456)

The original native compiler moved from the repository root into `native/`. The browser crate remains dependency-free and unchanged. From `native/`, `cargo run --locked --bin atto_telemetry_ids -- check examples/source-ids-main.atto examples/source-ids-main.registry.json` verifies the registry against the checked scalar MIR; `locate` and `sync` retain the original routine-only lookup and exclusive proposal semantics. `attoc --compile-with-source-ids` emits the paired native object and source-map sidecar, with exclusive output creation, but the pair is not transactional and no embedded instrumentation or artifact attestation is claimed. The candidate retains all original registry/CLI regressions. Current source path and regular-file checks are best-effort, not proof against hostile concurrent directory replacement. Native crate tests, formatting, lint and actual linked guest qualification remain required.

### Atomic source-ID bundle (Linux, opt-in)

Use `attoc --compile-with-source-id-bundle <source.atto> <registry.json> <logical/source.atto> <new-bundle-directory>` to publish `object.o`, `source-map.json` and `binding.v1` together. The parent directory must already exist and be controlled by the caller. A private same-parent staging directory is populated and synchronized before Linux `renameat2(RENAME_NOREPLACE)` makes the complete directory visible. Existing files, symlinks and directories are never replaced. Unsupported rename semantics fail closed. A successful rename followed by a parent-directory synchronization failure reports an error with uncertain durability; the published directory may exist. Process interruption before rename can leave uncommitted staging directories; they are not published bundles. This mode does not protect against hostile directory replacement or subsequent file modification, or attest source snapshots. `binding.v1` binds the exact object and source-map bytes with role-specific SHA-256 digests in the canonical 184-byte format from the parity contract. A consumer must obtain the expected SHA-256 of `binding.v1` independently from a trusted producer and verify the actual byte buffers it will consume. The bundle alone does not authenticate the publisher or prevent replay; no filesystem loader or ABI admission is provided yet. The legacy two-path option retains its documented nontransactional behavior. Non-Linux targets reject the bundle mode.


The canonical native compiler executable is `attoc` (build from `native/`); `atto` is the developer CLI. The deprecated `oresc` binary remains an alias to the same compiler implementation for existing scripts. The browser compiler is a distinct Cargo package with its own `attoc` target; select the appropriate package/target rather than installing both to the same path. Legacy `.ores` fixtures remain supported during migration.

### Verified native bundle loading (Linux)

The library `bundle_loader::load(path, expected_digest)` returns an owned `VerifiedBundle` with read-only object and source-map byte slices. The caller must obtain the expected digest independently from a trusted producer. The selected directory is pinned, final symlinks and nonregular entries are denied, and child file descriptors are pinned before reopening through Linux procfs. The loader caps object bytes at 64 MiB, map bytes at 16 MiB, and binding bytes at 184. It returns no bytes until role-specific digest verification succeeds. Consumers must use these owned bytes, not reopen original bundle paths. Ancestor path selection, trusted procfs, linker staging, ABI admission, provenance and replay protection remain separate concerns; this is not a linker or executor. Other platforms reject the load operation.
