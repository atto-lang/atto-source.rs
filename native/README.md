# Oreslang Rust compiler

Independent Oreslang frontend, MIR and native code generation with Cranelift; neither LLVM nor GraalVM is a dependency.

This implementation deliberately begins with a **narrow executable subset**, not a claim of language completeness. A zero-argument static function returning an int64 arithmetic expression is tokenized with Logos, parsed into an AST, validated/lowered to MIR, and compiled by Cranelift to a native object file.

Quick start:

    cargo test
    cargo run --bin oresc -- examples/answer.ores target/answer.o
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

The original native compiler moved from the repository root into `native/`. The browser crate remains dependency-free and unchanged. From `native/`, `cargo run --locked --bin atto_telemetry_ids -- check examples/source-ids-main.atto examples/source-ids-main.registry.json` verifies the registry against the checked scalar MIR; `locate` and `sync` retain the original routine-only lookup and exclusive proposal semantics. `oresc --compile-with-source-ids` emits the paired native object and source-map sidecar, with exclusive output creation, but the pair is not transactional and no embedded instrumentation or artifact attestation is claimed. The candidate retains all original registry/CLI regressions. Current source path and regular-file checks are best-effort, not proof against hostile concurrent directory replacement. Native crate tests, formatting, lint and actual linked guest qualification remain required.

## SC-01 local separate compilation pilot

Run from a fresh build directory with the native oresc binary on PATH.
Use authenticated local inputs and a trusted directory. This example targets Linux.

```sh
echo 'pub fnc bump(int x): int { return x + 1; }' > dep.atto
oresc --emit-library pkg @org.project.math dep.atto lib
ar rcs libmath.a lib/library.o
rm dep.atto
echo 'pub fnc main(): int { return bump(41); }' > app.atto
oresc --use-header pkg:zed @org.project.math lib/library.atto.h app.atto app.o
cc -Wl,-z,text app.o libmath.a -o app
./app  # exit status 42
```

The single-header modes expose all exports from one package. Bare
`pkg` selects `zed`. Other labels require an exact match. The driver supplies
files directly and handles registry resolution, publisher trust and lock verification.

The candidate header is canonical compact JSON with ordered fields abi,
target, provider, package and exports. Each sorted export gives a name and
positional arity (up to 16, at most 128 exports). All arguments and results
are signed i64 values. Calls are synchronous and nonblocking, use no guest
heap and can trap on overflow. Unsupported types, actors, generics and
suspension have no encoding. The v2 emitter uses Cranelift's baseline target
settings. A consumer can still read v1 headers to link existing v1 libraries
on compatible CPUs. Rebuild v1 consumers when migrating their libraries to v2.

### Link compatibility

For v2 let H denote lowercase hex SHA-256 of UTF-8 bytes with no trailing newline.
Compute P as `__atto_sc01_v2_` followed by H of `abi|target|provider|package`.
The symbol is `__atto_sc01_v2_` followed by H of `P|name|arity`, an underscore
and the source name. Arity is decimal. Vertical bars are literal separators.
Adding unrelated exports leaves the existing symbols stable. Changing a
called signature invalidates its relocation. The v1 reader retains the
whole-header fingerprint. Linux tests reconstruct both versions independently
and exercise C callers and providers. This only covers the scalar C ABI.

### Pinning an object

The producer prints H of `atto-native-pair-v1:H(header):H(object)`, using the
raw file bytes for the inner digests. A trusted build driver must supply that
expected value independently. Never derive it from an untrusted download.
For example, with PIN supplied from an approved build record, run

```sh
oresc --use-pinned pkg @org.project.math "$PIN" lib/library.atto.h lib/library.o app.atto checked
cc -Wl,-z,text checked/app.o checked/library.o -o app
```

The command checks the pin before compiling and copies the verified object
from memory into the new output directory. Link that copy. Replacement
implementations need a fresh pin even when ABI compatible. The object limit
is 16 MiB. Use trusted directories, and discard incomplete outputs after
interruptions. The pin checks content integrity only. Publisher identity,
semantic verification and registry lock resolution remain external.

### Selecting functions from multiple packages

Use `--use-packages` for explicit imports before the first function. Only
selected functions enter the consumer's scope. Each provider and dotted
package must match a pinned header exactly, including any leading `@`.

```atto
import fnc twice from pkg:internal '@org.project.math';
import fnc bump from pkg @org.project.math;
pub fnc main(): int { return twice(bump(20)); }
```

Supply one trusted pin, header and object per package. Use a fresh output
directory and link its contents only after the compiler succeeds.

```sh
oresc --use-packages multi.atto selected \
  "$ZED_PIN" zed/library.atto.h zed/library.o \
  "$INTERNAL_PIN" internal/library.atto.h internal/library.o
cc -Wl,-z,text selected/*.o -o multi
```

The driver may supply up to 16 artifacts and 64 MiB of objects in total.
The compiler rejects duplicate provider, package and module identities, unused packages,
duplicate bindings and more than 128 imported functions after expansion.

Flat scalar headers expose one root module named after the package's last
segment in this pilot. Use an alias when two providers share a module name.

```atto
import module math from pkg '@org.project.math';
import module math as other from pkg:internal '@org.project.math';
pub fnc main(): int { return other.twice(math.bump(20)); }
```

Only public header entries are callable through the qualifier. Bare calls
require a separate function import or a local declaration. Local functions,
parameters and bindings cannot shadow a module.

Run `cargo test --locked --test separate` in native/ to exercise the
compiler and the Linux archive relink and mismatch tests.

### Declared modules and offline builds (SC-01 v3)

Each declared module occupies one source file and produces one header and
object. Use the same provider and package for several separately compiled
modules. A dotted module path is matched in full. Its last component is the
default local name. Importing a parent does not grant access to descendants.

```atto
define module front.lexer {
    pub fnc run(int x): int { return x + 1; }
}
```

```atto
define module api {
    import module front.lexer from pkg '@acme.compiler.core';
    pub fnc compute(int x): int { return lexer.run(x); }
}
```

```atto
import module api from pkg '@acme.tools.driver';
pub fnc main(): int { return api.compute(41); }
```

Build these files locally with a trusted compiler and sources.

```sh
L=$(oresc --emit-library pkg @acme.compiler.core lexer.atto lexer)
D=$(oresc --emit-library pkg @acme.tools.driver driver.atto driver \
    "$L" lexer/library.atto.h lexer/library.o)
oresc --use-packages app.atto selected \
    "$D" driver/library.atto.h driver/library.o \
    "$L" lexer/library.atto.h lexer/library.o
cc -Wl,-z,text selected/*.o -o app
```

The v3 ABI keeps the checked synchronous i64 contract. Canonical JSON adds
`module` and, when nonempty, `requires` before `exports`. The latter holds
sorted unique direct artifact pins. Both symbol prefixes use v3 in place
of v2 and the first hash appends `|module` to the identity. Pins are excluded
from symbol names. Replacing a dependency still requires refreshing the
dependent header and its pin. Flat sources continue to emit v2.

Supply the entire reachable graph to each compilation. Missing pins,
unreachable extras and duplicate module identities fail before output.
Transitive objects provide linkage only. Import modules explicitly for
source visibility. Single-header modes reject v3.

For offline builds, a trusted driver can export the selected graph to
a native lock projection. Its first line is `atto-native-lock-v1`, followed
by one lowercase pair pin per line in strictly ascending byte order. Store
each pair as `<pin>.atto.h` and `<pin>.o` under a trusted cache directory.

```sh
oresc --use-locked app.atto selected native.lock cache
```

This local input format does not resolve versions, authenticate publishers,
download artifacts or parse the Zed-Pkg registry lockfile. Trust the lock
independently of the cache. The Linux integration test covers three packages,
four modules, deleted sources and an altered cache object.

### Offline Zed-Pkg v1 archives

```sh
oresc --use-zed-lock app.atto selected .zpkg.lock bindings.toml "$HOME/.zpkg"
cc -Wl,-z,text selected/*.o -o app
```

This mode consumes a trusted, already resolved package-only TOML lock and
a trusted local mapping. Give each locked organization/name pair exactly
one binding. The version and source must match literally. For example,

```toml
[[binding]]
org = "acme"
name = "core"
version = "1.0.0"
source = "https://registry.zpkg.net"
package = "@acme.compiler.core"
```

The reader follows the [Zed lock schema](https://github.com/zed-pkg/zed-cli/blob/2dd7ef73412d1de9975806cc110b817fc7f2b7f4/schemas/zed-interfaces/lockfile.json)
and [cache naming](https://github.com/zed-pkg/zed-cli/blob/2dd7ef73412d1de9975806cc110b817fc7f2b7f4/src/store.rs).
The cache path is `cache/<archive-sha256>.tar.gz` for either locked format.
The native pilot expects a specific payload layout. Each ZIP or tar.gz
archive contains only regular root-level `<pair-pin>.atto.h` and
`<pair-pin>.o` files for one or more v3 modules of the mapped Zed package.
Use the pair pin printed by `--emit-library`. Other assets, directories,
mirrors, native-dependency and nix-adapter records are unsupported.

The reader checks archive size and digest before decoding in memory. It
limits total compressed and expanded input to 65 MiB each. The usual
16-module, 64 MiB object and graph checks still apply. Use trusted cache
parents. A trusted driver must verify publishers and lock provenance before
invocation. A signed_by field alone confers no trust. This command neither
contacts a registry nor resolves ranges. The Linux test uses local fixtures
and requires zip, tar, sha256sum and a C toolchain.

### Publisher verification and exact locked registry fetches

```sh
oresc --use-zed-signed app.atto selected .zpkg.lock bindings.toml "$HOME/.zpkg"
oresc --use-zed-registry app.atto fetched .zpkg.lock bindings.toml
```

Both commands require a trusted `publisher_key` in each binding. Supply
the independently authenticated Ed25519 public key in Zed multibase
base58btc encoding. Require matching `signing_key` and `signed_by` in the
lock. The offline command also needs a driver-provided
`cache/<archive-sha256>.version.json` for each package. This sidecar contains
the registry VersionMetadata response. The legacy offline command also
requires verification when any of these key fields are present.

The registry command uses curl from the trusted system PATH and requests the exact locked version from the trusted
HTTPS origin at `/v1/packages/{org}/{name}/versions/{version}`. It checks
the locked fields and verifies the unique matching Ed25519 signature over
[VersionAttestationV1](https://github.com/zed-pkg/zed-interfaces/blob/00ee339017ff40f0a66cade4f8b509b0d6e08b9d/src/rust/signing.rs).
Only then does it request `/v1/artifacts/{sha256}` from the same origin.
It ignores advertised download URLs, rejects redirects and yanked versions,
and leaves the cache and lock untouched. The archive and module checks
above apply to both paths. Registry origins must have no path prefix.
Public endpoints only. Mirror lists and version ranges are unsupported.

Use current trusted bindings. The compiler does not discover keys, check
online revocation or establish the freshness of offline metadata. The
registry source and Atto identity mapping are local policy outside the
signed payload. Test coverage uses a simulated registry transport.

### Comparing a dependency upgrade

```sh
oresc --describe-header before/library.atto.h
oresc --compare-headers before/library.atto.h after/library.atto.h
```

Both commands decode canonical headers for the current target. They need
neither source nor object bytes. The declaration report projects the checked
scalar ABI into explicit per-export parameter and result passing, execution,
blocking, heap, trap, borrow and callback information. Unknown profiles fail
decoding. This describes the interface's promises and does not prove the
behavior of native code.

The semantic digest covers provider, package, declared module, member and
the scalar contract. The linkage digest covers target, ABI and actual linker
symbol. Compare only matching provider, package, module and target identities.
Results are sorted by export name.

* Check references to removed or semantically changed exports.
* Regenerate affected relocations for linkage changes, even if the source
  contract is unchanged. A legacy v1 to v2 upgrade is one example.
* Consider added exports when rechecking wildcard resolution or conflicts.
* Refresh dependency selection when requires_changed is true.

An empty diff can still mean a changed implementation. Verify the new
artifact pin and relink when object bytes change. The reports provide
inputs for an incremental driver and do not skip compilation by themselves.

### Record direct calls for AttoIndex

For flat SC-01 clients, pass the same header and client sources used by
`--use-header`. Each source needs a unique build unit ID.

```sh
oresc --describe-header before/library.atto.h >before.json
oresc --scalar-callers pkg:zed @acme.demo.math before/library.atto.h \
  first first.atto second second.atto >callers.json
```

This checks each client through MIR and effect validation without emitting
code. The atto-scalar-callers-v1 report binds sorted, deduplicated export
uses to the exact declaration report bytes, including the final LF. All
functions count, including helpers. The batch fails for duplicate IDs,
invalid calls or units without an imported call. Limits are 4096 units,
4 MiB total source, 16384 edges and 1 MiB output.

The driver must supply every dependent unit from the same build. This
command cannot detect omitted files, validate object provenance or track
changes to the clients themselves. Declared v3 modules need separate
package resolution and are rejected here.

### Checked scalar package builds on Linux

The experimental `oresc --build-scalar` driver emits and links declared
SC-01 modules. All source and archive paths are relative to the working
directory unless absolute. Use a trusted plan, workspace, compiler, PATH
and host C linker. This command invokes `cc`, never the output program.

For a minimal example, create `math.atto` and `app.atto` in an empty directory.

```atto
define module math {
    pub fnc bump(int x): int { return x+1; }
}
```

```atto
import module math as m from pkg '@acme.demo.math';
pub fnc main(): int { return m.bump(41); }
```

Use the following local build plan in `plan.toml`.

```toml
version = 1
entry = "app.atto"
[[library]]
package = "@acme.demo.math"
source = "math.atto"
```

```sh
id=$(oresc --build-scalar plan.toml cold)
oresc --build-scalar plan.toml warm cold "$id"
```

Keep the printed receipt SHA-256 in trusted build metadata. Each output
directory must be new. The driver writes `program`, objects and compiled
contracts before it publishes `receipt.json`. Ignore interrupted generations
without a matching receipt. Prior directories remain untouched. A supplied
receipt with the wrong digest or a mismatched reused object fails the build.
Omit the previous directory and digest for a clean rebuild.

List libraries in dependency order. The default provider is `zed`. Set
`provider = "internal"` for a library imported with `pkg:internal`.
The entry must reach the whole graph. The build admits up to 16 modules,
16 MiB per object and 64 MiB of library objects in total. Every local
source is checked on each build. Reuse skips code generation when the
compiler executable, target, source, module linkage and all consumed
signatures still match. Every successful build links the current objects.
A private edit can refresh the pins of several modules without changing
their object bytes. Inspect `units` in the receipt for the actual decisions.

#### Standalone compiled distribution

```sh
pin=$(oresc --emit-library-v4 pkg @acme.demo.math math.atto dist)
```

The command accepts additional dependency triples of PIN CONTRACT OBJECT
and emits `library.contract.json` and `library.o`. The v4 envelope is a
canonical JSON projection of the declared v3 native header. The independent
pair pin authenticates that header and the exact object against a trusted
expected value. Obtain it from release policy. Never trust a pin merely
because it accompanies an object. For a source-free build, replace the
library section in the plan with the following block and substitute the
trusted pin.

```toml
[[binary]]
pin = "<64 lowercase hex digits>"
contract = "dist/library.contract.json"
object = "dist/library.o"
```

The profile allows checked synchronous i64 by value only. Contracts with
borrows, callbacks, suspension, generics or unknown fields are rejected.
This envelope is distinct from the semantic `.attoi` and C header formats.

#### Frozen Zed dependencies

A plan can combine local libraries and binaries with one frozen Zed store.

```toml
[zed]
lock = ".zpkg.lock"
mapping = "bindings.toml"
home = ".zpkg"
signed = true
```

Signed mode uses the existing trusted publisher mapping and offline
attestations. Set `signed = false` only for trusted lock-based use.
Archive validation runs even for a warm build. Existing Zed archives
keep their original v3 member names. External modules carry no fabricated
caller information. Their own immutable pins fix their dependency closure.
