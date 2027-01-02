> **AI agent instructions (organization-wide):** Before working on code, issues, or pull requests, read and follow the [organization `AGENTS.md`](https://github.com/atto-lang/.github/blob/main/AGENTS.md), including its **merge-first stealth-development policy**. Honor any repository-local `AGENTS.md`, explicit holds, and GitHub-enforced rules.

# atto-source.rs: AttoLang Rust compiler

## Shared return values

For a shared result, use `fnc view(Item x): Borrow<Item> { return x; }` or
`fnc view<lt! a>(Borrow<Item, lt=a> x): Borrow<Item, lt=a> { return x; }`.
Both `lt!` and `lifetime!` bind names in a generic parameter list.
Calling either spelling in a function body produces `E_LIFETIME_CONTEXT`.
In this compiler, pure private helpers may forward the result of an earlier
checked helper to a straight-line caller. The original owner stays borrowed
until the last read. Recursive calls and arbitrary effectful bodies are
outside this lowering.

The shared-return workflow checks both profiles and runs the borrowing
corpus on the default release compiler. From the pinned platform checkout,
run `node tests/implicit-borrow-rust-wasm.mjs /path/to/attoc` to reproduce it.

## Guest execution requirements

[Atto execution policy](https://github.com/atto-lang/atto-spec/pull/951) requires **full guest AOT** even during development and debugging. OresVM dispatches compiled entries. No Atto interpreter, first-use compilation or fallback is permitted. Reject unsupported paths before emitting executable code.

JIT may only optimize existing compiled paths or instrument authorized side effects such as logs and traces. Sealed images forbid both forms of JIT. Test the same artifact with JIT disabled first. Compare results, errors, application effects and cleanup after enabling and removing optional probes. Qualify guest and process zero-GC separately.

**Dependency linkage and call dispatch are independent.** Static linkage includes a dependency in the image. Dynamic linkage binds an authenticated, ABI-compatible precompiled module before its initializers run. Either can use a fixed call target or select among admitted compiled targets at runtime. For example, a shared library can export one fixed function, and a static executable can use a vtable. Mixed linkage chooses per dependency. Sealed builds require static guest linkage but still permit closed dynamic dispatch. Neither choice authorizes runtime compilation or live rebinding. Only actors may upgrade under the separate generation protocol. See [package linkage](https://github.com/atto-lang/atto-spec/blob/main/language/package-linkage-profiles-v1.md).

Wasm emission is a build stage. Bind the emitted module to an offline-precompiled image and exercise it in a compiler-free host. Browser execution alone cannot establish full AOT.


## Collection indexing, slicing and spread (syntax-only candidate)

## WebAssembly architecture and repository relationships

AttoLang uses **one shared Rust compiler for WebAssembly and multiple execution hosts**, not a separate compiler for each JavaScript engine.

| Repository | Responsibility |
| --- | --- |
| [atto-source.rs](https://github.com/atto-lang/atto-source.rs) | Rust-authored AttoLang compiler: parses and checks `.atto` source and emits WebAssembly among its supported targets. The compiler itself can run natively or as Wasm (including in a browser). |
| [atto-source.wasm](https://github.com/atto-lang/atto-source.wasm) | JavaScript-hosted Wasm runtime: loads and executes compiled guests, provides worker/actor infrastructure and bridges to host-native APIs. Browser and Node.js integration exists in bounded profiles; Bun and Deno are intended host profiles, not claims of complete support. |
| [atto-source.wasmtime](https://github.com/atto-lang/atto-source.wasmtime) | Native Rust/Wasmtime execution host: runs compatible WebAssembly without a JavaScript engine, with an offline AOT precompiler and a separate compiler-free runner. Currently experimental, not production-enabled. |

```text
AttoLang (.atto)
    |
    v
atto-source.rs (shared compiler)
    |
    v
WebAssembly (.wasm) + host ABI / binding requirements
    |
    +--> atto-source.wasm
    |      Browser / Node.js / Bun / Deno host adapters
    |
    +--> atto-source.wasmtime
           Native Wasmtime / strict AOT
```

The same portable Wasm artifact can run on compatible hosts when their Wasm features, ABI, imports and capabilities match. Host-specific imports may require a different target profile or binding metadata, not a fork of the compiler. Compiler deployment (native or Wasm) is distinct from guest deployment. Existing LLVM-to-Wasm integration is another producer of compatible artifacts, not a second source compiler in the runtime repository.

### Host-native imports and portability (design target)

The following proposed AttoLang package imports describe the intended interoperability interface; they are **not a claim of implemented syntax, package availability or full API coverage**.

```atto
import bun from pkg 'bun';
import nodejs from pkg 'nodejs';
import deno from pkg 'deno';
import browser from pkg 'browser';
```

These packages should expose typed bindings to the **actual** host APIs (e.g. `Bun.serve`, `node:fs/promises`, `Deno.readFile`, browser DOM and Web APIs), not reimplement those environments in AttoLang. Package names are AttoLang namespaces, not necessarily literal JavaScript module specifiers. Bindings may use AttoLang snake_case names while forwarding to original host functions. Bun/Deno Node.js compatibility must be checked per API/version rather than assumed.

- **Compiler:** generic foreign-import resolution, type/ownership/effect checking, host-profile and capability validation, and lowering to Wasm imports/binding metadata. Unsupported or unauthorized imports must fail closed.
- **JavaScript host:** host-specific typed package declarations and adapters in atto-source.wasm (proposed `library/pkg/{browser,nodejs,bun,deno}` and `src/hosts/{browser,nodejs,bun,deno}`), native API dispatch, JS/Wasm value conversion, promises/suspension, exceptions, callbacks and foreign handle lifetimes. No separate browser/Node.js/Bun/Deno compiler repos are needed.
- **Native host:** atto-source.wasmtime implements compatible native/WASI host capabilities where supported; it does not supply JavaScript globals or JS package imports by default.
- **Portable code:** prefer portable AttoLang standard-library APIs where available. Explicit host-specific imports should be checked against the chosen host; reject incompatible combinations rather than silently emulate them.
- **Shared contracts:** coordinate the normative foreign-import, ownership and capability semantics with [atto-spec](https://github.com/atto-lang/atto-spec), target profiles with [atto-target-profiles](https://github.com/atto-lang/atto-target-profiles), and exact guest tests with [atto-platform-conformance](https://github.com/atto-lang/atto-platform-conformance) and [atto-compilers-parity-testing](https://github.com/atto-lang/atto-compilers-parity-testing). Coordinate reusable host declarations with the direct JavaScript code-generation backend [atto-source.js](https://github.com/atto-lang/atto-source.js).

Foreign imports must preserve actor isolation, ownership/lifetime constraints, permission checks, error semantics and AOT restrictions. Host-unit tests, compiler acceptance and executed guest tests are distinct evidence; roadmap statements do not establish parity or release readiness.

## Bounded relative-file constant import guest candidate (not CI-verified)

This branch implements a first **scalar-literal-only** executable import path:

```atto
// config.atto
define pub const int status_valid = 200;

// main.atto
import const status_valid as ok from "./config.atto";
pub fnc main(): int { return ok; }
```

`src/const_import_link.rs` accepts only directly declared public/private
`int`, `bool`, and `string` literal values in bounded one-hop relative
`.atto` files. It checks declared type against the literal, visibility,
duplicate aliases, assignment attempts, caller-supplied path normalization,
and other unsupported uses. Proven scalar literals enter the existing
production type checker and Wasm emitter, with no runtime mutable global.

**Remaining unsupported:** package selector `"std.http"`, mixed kinds of
import, initializer expressions, and runtime-once `std.env.read_env` /
legacy `os.read_env`. In particular, the build host environment must
**never** be substituted for a guest startup environment. These forms
fail closed rather than producing an unverified guest executable.
The native CLI must separately canonicalize the actual file it loads.

The added Rust `tests/const_import_link.rs` and Node
`tests/constant_import_guest.mjs` tests cover a Wasm guest and negative
no-artifact paths, including symlink escape denial. Once source-owned CI
admits a real runner, verify with:

```sh
cargo test --locked --test const_import_link
cargo test --locked --test constant_import_syntax
cargo build --locked --release --bin attoc
ATTOC=target/release/attoc node tests/constant_import_guest.mjs
```

**Evidence:** not executed on exact head, no positive guest CI claim.
The source repository's private-source export allowlist currently has
zero destinations approved; do not use cross-org Git-tree mirroring
without a separately authenticated, reviewed authorization and active
export guard.

## Package-root import paths

Linked imports accept these forms as well as `./` and `../` paths:

```atto
import ns math from "+src/math.atto";
import tools from "+src/tools";
```

- `"+src/math.atto"` starts at the package root, the folder with `.atto.pkg.toml`. `attoc` refuses it when there is no manifest.
- `ns` means `namespace`. An import of a `+` path without a kind is a namespace import.
- A path may leave out `.atto`.

## Names of one namespace

In a build with `--package` or `--package-root`, files of one folder share a namespace. They use each other's top-level declarations without an import:

```atto
// src/limits.atto
fnc max_header(): int { return 8192; }          // every file of this folder
internal fnc rounded(int n): int { return n; }  // this file only

// src/main.atto
pub fnc main(): int { return max_header(); }
```

| First line of the file | Shares names with |
| --- | --- |
| none, or `use folder namespace;` | files of this folder |
| `use namespace a.b;` | files of that namespace, in any folder. `a/b` and `a.b` are folders of it too |
| `use default namespace;` | files of the package's top folder |
| `use file namespace;` | nothing |

- `internal` works on functions, types and modules. An import cannot reach it either.
- A namespace holds a name once. Two functions may share one when their parameter types differ.
- Folders above and below are other namespaces: import from them, and only what is `pub`.
- `attoc` looks for other files only when the program does not compile without them. An error then lists the files it read.
- The rules are in atto-spec `decisions/2026-12-31-folder-namespaces.md` and `decisions/2026-12-31-same-namespace-access.md`.

Limits: outside the program's own namespace, shared files can hold only functions, classes and modules, as for any import. A file that holds only a module must import what it uses from such a namespace. The browser project API cannot list a folder, so there only files that are imported share names.

## Library files

The library comes from [atto-common-source](https://github.com/atto-lang/atto-common-source). `vendor/atto-stdlib/lock.json` pins the exact files. A program imports one by its name there:

```atto
import module dag from "atto.core/dag";
import fnc tcp_local_port_valid from core.net.tcp_policy;
```

This compiler embeds the files it can compile; `src/shared_units.rs` lists them. `tests/shared_library_import.rs` lists the others, mostly files with classes, which the compiler in `nominal/` takes. Write new library code in atto-common-source, not here.

## Packages that use other packages

`attoc --package app/src/main.atto -o out.wasm` follows the `[dependencies]` of the nearest `.atto.pkg.toml`:

```toml
[package]
name = "@acme.bar.app"
version = "1.0.0"

[dependencies]
"@acme.bar.baz" = { path = "../baz" }
```

```atto
import default as baz from pkg '@acme.bar.baz';       // its default namespace
import http as web from pkg '@acme.bar.baz';          // a namespace it publishes
import fnc http.connect from pkg '@acme.bar.baz';
import class http.Client from pkg '@acme.bar.baz';
import module http.pool as pool from pkg '@acme.bar.baz';
```

- The rules are in atto-spec `language/package-dependencies-v1.md`. The whole graph is checked before any source is read.
- A package can import only what its own manifest lists, and only from namespaces that the other package publishes under `[namespaces]`.
- `"@acme.net.http" = "1.4.2"` is found through the `.atto.lock` beside the root manifest: a copy in the project (`vendor:`) or a link in `~/.atto/deps` (`deps:`). `ATTO_HOME` moves `~/.atto`. Every file of a locked package is checked against its `tree_sha256` first, and nothing is ever downloaded.
- A build without `--package`, a locked source snapshot and the browser project API refuse packages with dependencies.

## Named callable return annotations (strict target)

Under the new strict named-callable rule, every function, routine, class/actor method (including static and out-of-line methods) and actor `receive` handler must explicitly specify a result. Write `-> int`, `-> void`, or opt into `-> infer`. The `: T` / `: infer` spelling is also legal; concrete types are preferred. Missing annotations produce `E_RETURN_ANNOTATION`, never a silently inferred `void`. Constructors and contextual lambdas are separate grammar categories.

The browser compiler branch implements conservative return inference for simple literal, parameter and arithmetic returns, with `E_RETURN_INFER` on opaque or conflicting results. It does **not** provide complete typed whole-program inference. This is a source-breaking change: existing fixtures and examples that omit a return result need an individually checked migration. Do not blindly rewrite omissions to `void`. CI execution and native/other-backend parity are **not verified** by this README.

## Experimental source-compiled scalar collection guest (draft PR #320)

A strictly bounded `define struct` + `Array<T, layout=aos|soa|aosoa(N)>`
profile lowers one fixed-length `int`-field collection in `fnc main() -> int`
into the existing typed IR and **actual guest Wasm linear memory**. It admits
constant struct field literals, checked constant-index row `+=` mutation,
and checked column reads; it does **not** admit general-purpose indexing,
borrow escaping, copy/transfer, actor messaging, dynamic sizes or SIMD.
Unsupported syntax fails closed; this is not the general production Array type.

### Layout arrays in ordinary functions

A source outside that grammar can use the same arrays as locals of any function:

```atto
val ps: Array<Particle, layout=soa> = [Particle{x: 10, velocity: 2}, Particle{x: 22, velocity: 4}];
for (let i = 0; i < ps.length; i++) { ps[i].x += ps[i].velocity; }
stdio.println(ps.columns.x[1]);
```

- `a[i].f`, `a.columns.f[i]` and `a.length` work with any `int` index. `=`, `+=`, `++` and `set a[i].f <- v` change an element of a `val` or `let mut` array. A plain `let` array is read-only (`E_IMMUTABLE`).
- The elements are stored in the requested order, and the generated code computes the address. The layout never changes a result.
- A literal index outside the array is `E_LAYOUT_BOUNDS`. Any other bad index is a contained trap with panic code 10, as for plain arrays: `finally` runs and `catch` does not.
- Limits: `int` fields, up to 8 per struct, and 1024 cells per array, counting empty lanes in the last `aosoa` block.
- Refused for now: passing, returning, renaming or capturing an array, and reading or replacing a whole row.

To verify the first executable milestone with a real native compiler:

```sh
cargo test --locked collection_layout_guest
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release --bin attoc
ATTOC=target/release/attoc node tests/collection-layout-guest-execution.mjs
```

The JS test invokes `attoc` on `.atto` source, instantiates emitted Wasm,
checks `main() == 15`, and inspects guest memory for physical SoA columns
`[15,30,20,40,1,2]`. A Rust host-storage unit test alone is not evidence.
Current CI is not verified until a job with nonzero executed steps succeeds.
See spec #77, Rust #312/#315/#320 and conformance #71.


## Explicit deep-copy operator (bounded generated-class AOT milestone)

The production Rust/Wasm frontend recognizes contiguous `copy!!` as a
separate ownership operator. The separated spelling `copy! !expr` remains
a shallow scalar copy of logical negation. The source operand is evaluated
**exactly once** and the sender's original local remains valid.

- Scalars (`int`, `bool`, `float`, immutable `string`, nominal `enum`) are
  copied by value without a heap allocation.
- **Ordinary flat classes** whose full stored field inventory consists only
  of these identity-free values now receive a compiler-generated, private
  AOT function. It bump-allocates a fresh class object, then performs typed
  load/store of every field. It does not invoke the class constructor or
  re-run field initializers. Each invocation allocates a separate root.
- `copy!` on classes is **not** enabled by this milestone; it still requires
  its own separately verified shallow Copyable witness.
- Classes with nested class/actor/collection/resource references, state
  containers, and erased/unproved types fail closed with
  `E_COPY_DEEP_UNSUPPORTED`. A class with an explicit `copy_deep` method is
  rejected for this operator with `E_COPY_OVERRIDE` until verified hook
  chaining is implemented. Exclusive mutable loans reject with `E_BORROW`.

This is **not yet a general graph copier**. The current Wasm object format
has no general dynamic-subtype tag, and the baseline browser frontend does
not lower mutable `Array<int>` or inherited class layouts. Graph cycles,
nested reference identity, memoized copy contexts, native AOT targets,
`Object.copy_deep()` methods, actor mailmen, and cross-actor Sendable/
Serializable provenance all remain separate implementation milestones.

Pass/fail `.atto` fixtures are consumed by the native Rust compiler test
harness and the existing guest Wasm execution harness. The newly added
`tests/copy_doublebang.rs` checks actual compiler-produced Wasm bytes;
it does not alone prove runtime isolation. **Only a test run whose job steps
executed on the exact branch commit can be reported as PASS.** Source-org
GitHub Actions currently failed with zero recorded steps; those jobs are
`NOT_EXECUTED`, not compiler or guest failures.

The compiler now imports the canonical closed-world copy-plan preflight
directly from the borrow-checker. `src/copy_graph_v1.rs` has **identical Git
blob SHA** `3008a139cfba41131839de3567a263163152cf00` to the
Rustfmt-hardened borrow-checker model. The compiler constructs copy
descriptors from actual resolved class field types and authenticates the
concrete flat class before **both** emitting generated copy code and lowering
a `copy!!` call. The source CI hashes the vendored module to detect drift.
This cannot authenticate dynamic mutable Array graphs or prove actor Sendable.

A full **728-blob source-tree** mirror passed funded alternate-org CI:
Rust 1.85.1 full Cargo tests, 492 AttoLang conformance assertions, 444
native-versus-Wasm compiler comparisons, and native/Wasm compiler builds
([CI run #44137504046](https://github.com/gha-indie-worker/atto-ci/actions/runs/44137504046)).
Whole-project formatting and strict Clippy still have pre-existing drift;
no green whole-project lint claim is made. The bounded actor graph copying
model has its own 196-test Rust receipt, but does not lower `Array<T>`
or actor messages in this compiler.

Candidate normative contract: atto-lang/atto-spec PR #39. Canonical
type-graph admission and the nonproduction GraphCopyContext model:
ores-truffle-oreslang/atto-borrow-checker.rs PR #32 (historical Oreslang provenance; current project: [atto-lang/atto-borrow-checker.rs](https://github.com/atto-lang/atto-borrow-checker.rs)).
Shared conformance candidates: atto-lang/atto-platform-conformance PR #64.

A Rust compiler from `.atto` source to WebAssembly. Its browser compiler build targets `wasm32-unknown-unknown`, so the [atto-playground](https://github.com/atto-lang/atto-playground) compiles and runs programs entirely in the browser. No server sees user source.

## Canonical AttoLang naming and specification

This is the canonical [atto-source.rs](https://github.com/atto-lang/atto-source.rs) home. Use `.atto` source, `atto-*` names, and `https://github.com/atto-lang/atto-source.rs.git` for Git remotes. AttoLang (formerly Oreslang / ores-lang) is the current name; use `attoc` for this compiler and `atto` for the developer CLI. Historical names are provenance or explicit compatibility identifiers only.

- **Normative contract:** [atto-spec](https://github.com/atto-lang/atto-spec), including the versioned ownership, borrowing, equality, lifetime, effects and module-constant contracts. New implementation work must use these specs, not old backend examples.
- **Guest parity:** [atto-platform-conformance](https://github.com/atto-lang/atto-platform-conformance) and [atto-compilers-parity-testing](https://github.com/atto-lang/atto-compilers-parity-testing). Pin the exact source/tree and toolchain; distinguish passed, failed, unsupported and not-executed outcomes.
- **Shared and target requirements:** [atto-common-source](https://github.com/atto-lang/atto-common-source) and [atto-target-profiles](https://github.com/atto-lang/atto-target-profiles). Parser-only acceptance and host-only tests do not prove guest execution.

## Identity-free value class admission (NOT EXECUTABLE)

The proposed `define value class` and visibility variants are recognized before product/nominal lowering and fail with `E_VALUE_UNSUPPORTED`, without guest Wasm output. The current compiler's class-backed struct/record profile is **not** an identity-free value representation. This is a safety gate only, not value construction, recursive equality, copying, inline layout or AOT performance support. See [atto-spec #60](https://github.com/atto-lang/atto-spec/pull/60) and [conformance #57](https://github.com/atto-lang/atto-platform-conformance/pull/57).

## Out-of-line class constructors and guarded state proposal (PARTIAL)

See [atto-spec PR #98](https://github.com/atto-lang/atto-spec/pull/98) for the target cross-backend class/struct receiver, `constructor (Type)(args): self`, and `define state on class Type as { ... }` contract.

The browser compiler admits `declare class Name;` followed by exactly one local concrete `define class Name as ... end`; an out-of-line `constructor (Name)(args): self { ... }` is lowered into that class's existing checked constructor path. Existing **immutable class** `mtd` receiver methods remain executable only within their restricted supported subset. The new code has **not** yet received executed exact-head compiler/guest CI evidence, so it remains a draft implementation.

Protected `define state on class` is recognized as a bounded nominal attachment but fails closed with `E_UNSUPPORTED`, because no per-instance guard runtime has been proven for this construct. Struct receiver methods/custom constructors are also rejected before the scalar-shape preview could represent them as identity-bearing classes. `declare struct` is a nominal forward marker, not an executable value layout. Actor constructors remain forbidden; this change does not introduce synchronous `ActorRef` method dispatch. No Java/LLVM/.NET/Forge parity is claimed.
## Collection indexing, slicing and spread (syntax-only candidate)

The parser now recognizes `arr[index]`, `arr[start:end]`, `arr[::step]`, `arr[::-1]` and contextual `...` expansion inside array/list literals and call argument lists. It produces separate AST nodes and specific malformed-slice errors; literal zero strides are rejected. Arrays of `int`, `float`, `bool` and `string` run: literals, indexing, element writes, loops, and passing them to and from functions. **The browser checker still returns `E_UNSUPPORTED` for arrays of objects, slicing and spread**. Do not treat a parsing test as a guest execution test or a claim of cross-backend parity. See `atto-lang/atto-spec/language/collection-slice-spread-v1.md` for the candidate contract and conformance repository for planned vectors. The open array implementation PRs #111 and #112 require separate reconciliation.

A Rust compiler from `.atto` source to WebAssembly. It is built for `wasm32-unknown-unknown`, so the [atto-playground](https://github.com/atto-lang/atto-playground) compiles and runs programs entirely in the browser. No server sees user source.

## Namespace and out-of-line receiver syntax (parse-only)

This frontend now has a bounded, parse-only grammar for the proposed use namespace
header, multiple declare actor statements in one file, and typed mtd receivers
such as (mut self: Foo1) and (self: Foo2), as well as the nominal
spelling (Foo1 self), unnamed (Foo1), and (Foo1 _) receivers.
The parser finds target declarations anywhere at file scope, while the
namespace header must still occur first. The target-only parser now accepts
`import * as math from "./math.atto";`, `import * as telemetry from pkg "core.telemetry";`,
and comma-separated names/aliases such as `import span, tracer as make_tracer from pkg "core.telemetry";`.
Dotted public export selectors such as `import telemetry.span as span from pkg "core";`
are parsed with bounded path length; brace-style named imports are not canonical.
Legacy `import module math from "./math.atto";` and `import pkg p from "+/pkg";`
remain parseable for migration. Imports are **not linked or executable** in this profile.
The parser rejects duplicate imported local bindings and duplicate actor
names, same-owner/name/arity receiver signatures, unknown receiver owners,
misplaced namespace headers, malformed signatures and excessive body nesting.

These are target declarations only. A new conservative semantic preflight resolves
receiver headers by namespace, nominal owner, name and arity (and checks public
visibility for external header lookups). It also rejects direct self field access,
unqualified handle_state, writes in critical-read, critical-write on immutable
receivers, escape of a bare state callback binder, suspension inside a critical
callback, and direct synchronous method calls on obvious local spawn bindings.
Unknown state field methods fail closed rather than being guessed pure.

## Typed receiver signature IR (not executable)

### Production AST linking (still deliberately no actor dispatch)

The target declaration parser now admits concrete `define actor Foo as ... end`
bodies alongside `declare actor Foo;`, and delegates concrete body parsing
to the existing production actor parser. The typed signature stage builds a
`Program` with ordinary `ActorDecl` nodes and a distinct, non-executable
`ActorInterface`. The production checker validates forward-definition
ownership and rejects duplicate concrete definitions, colliding state fields,
and duplicate or conflicting in-actor/out-of-line signatures. Forward-only
actors remain unlinked. Even when a concrete body parses, it is not yet
fully typechecked for ownership/effects and does not become spawnable in
this target profile; the browser still returns `E_UNSUPPORTED` with no Wasm.

The signature layer in src/target_typed.rs now resolves all nominal actor
declarations before typing the receiver parameter and return annotations.
Known scalar types and ActorRef<Actor> are resolved. Unknown names, void
parameters and bare actor values fail closed. ActorRef is a capability,
not permission to synchronously invoke receiver methods. The IR preserves
namespace, actor index, method name, arity, visibility and mutable receiver
semantics. A forward declaration alone is never spawnable (E_UNLINKED).

This signature graph is not the executable compiler AST and does not
typecheck method bodies, link definitions, or prove effect/borrow safety.
Compile constructs it before returning E_UNSUPPORTED; no guest actor Wasm
is emitted for these declarations.

This is NOT a full typed borrow checker: opaque field types, alias analysis,
effect inference, actor body linkage, cross-file symbols and actor runtime dispatch
remain unimplemented. Positive syntax checks do NOT generate guest Wasm; codegen
continues to return E_UNSUPPORTED for this profile. The public compile entrypoint still returns E_UNSUPPORTED for
this syntax, with no generated WebAssembly.

It compiles a **subset** of AttoLang. Everything outside the subset is rejected with a diagnostic, and a rejected program never produces an artifact. The compiler does not approximate unsupported features.

## First executable synchronous generator profile (bounded guest Wasm)

The compiler now emits **real guest WebAssembly** for a deliberately narrow
`fnc *gen name([int limit]): Generator<int>` profile: zero or one
immutable `int` parameter, finite source-ordered `yield` statements
containing nonnegative signed-i64-compatible integer literals, **one**
strictly checked loop form `for (let i = N; i <= limit; i++) do yield i; done`,
and at most one `yield* child()` or `yield* child(limit)` per
function. Delegation targets are statically checked and acyclic; their
arguments may be a signed-i64-compatible nonnegative literal or their
parent's immutable parameter. Computed delegate arguments remain gated.
Generator creation is lazy: it allocates an arena-owned continuation frame of
56 to 184 bytes (immutable i64 parameter, legacy counter, one child handle,
and one i64 slot for each local that lives across a yield, at most 16).
Generators with equally large frames share a free list, so a recycled frame
always has the right size. Only a consumer pull advances
its resume PC and yields one item. The typed `for value in values() do ...
done` loop owns a **fresh** iterator and automatically calls the guest
close operation on completion, `break`, and early function `return`.
Closed frames are recycled with incremented generations, detecting stale
handles and forbidding a double insertion into the free list. Before
entering the free list, close transitions through CLOSING, detaches and closes
an active child, then wipes the last yielded value, captured scalar parameter,
counter and all local slots. Header generation survives closure solely
for stale-handle fencing. The checked handle verifier also checks the actual
allocated arena high-water mark, not only the fixed Wasm memory limit.

The typed integer continuation CFG now performs fixed-point definite
initialization (intersection across all predecessor paths) and may-liveness
(union across every successor, including loop backedges). After each yield,
guest Wasm clears integer slots proven dead on every future path while
retaining loop-carried values. Object/borrowed values are still rejected:
this scalar-only analysis does **not** establish general borrow safety or
exception/cancellation-safe unwinding.

Delegation creates a child frame only on the first pull through its
`yield*` state, advances that child by at most one element per outer pull,
and transparently resumes outer statements after child DONE. Early outer
close recursively closes its active child before recycling the outer frame.
Delegation cycles reject with `E_GENERATOR_CYCLE` and chains deeper than
64 nested generators reject before guest emission.

The runtime's `new`, `checked_ptr`, `next`, and `close` are compiled
into the guest module; they do **not** use JavaScript generators, an
interpreter, or extra host imports/exports. Frames reside in the fixed
1 MiB guest-instance heap, not in a cross-actor global heap. Invalid
generator state/handle access panics with `panic_code=4`; heap exhaustion
continues to use `panic_code=3`.

**Now additionally admitted:** bounded typed control-flow generators
with up to 16 persistent mutable/immutable `int` locals, one immutable
`int` parameter, pure checked addition/subtraction/multiplication,
integer comparisons, boolean conditions, `if`, `while`, and
`break`/`continue`. Their CFG state advances through each expression and
branch, with locals restored on every `next()`. Declarations must be
top-level before control flow, cannot shadow other bindings, and must be
definitely initialized. Each pull has a 65,536-instruction dispatch budget;
a non-yielding loop traps deterministically with `panic_code=5`.

**Not yet admitted:** multiple generator parameters, object or borrowed
live locals, general calls/effects across suspension, nested-scope
declarations, nested generator-owned iterator loops, more than one
`yield*` per generator, exception-throwing or otherwise effectful
for-in bodies, async suspension, cancellation unwinding, and cross-backend
generator parity. Unsupported programs fail closed; there is no eager
substitution. Checked arithmetic traps terminate the guest instance rather
than supporting resumable unwinding. This is **not** the full AttoLang
generator language. The publicly pinned playground compiler remains
independently gated and must not relabel `yield*` previews as runnable.

The exact-blob alternate-runner conformance tests in
`tests/generator-execution.mjs` run real guest Wasm, verify byte-identical
native and wasm32 compiler output, 12,000-iteration frame reuse, early return and break cleanup, empty
generators, lazy nested `yield*`, cycle rejection, exact closed-frame
zeroization/generation checks, and unsupported construct rejection.

## Browser tagged ADT milestone (concrete generic profiles)

The browser Rust-to-Wasm frontend executes **three concrete ADT profiles**:
`Option<int>` (`Some(int)` / `None`), `Result<int,string>`
(`Ok(int)` / `Err(string)`), and `Option<Result<int,string>>`
(`Some(Result<int,string>)` / `None`). The nested profile preserves
the inner Result discriminant, including `Some(Err(...))`, without flattening.
General-purpose `Option<T>` and `Result<T,E>`, other nested ADTs,
mutable ADT payloads, generic classes, and cross-actor ADT transfer
remain unsupported and must not be advertised as implemented.

Postfix `?` now propagates the first executable tagged ADT profiles:
`Result<int,string>` (extract `Ok(int)`, return the original `Err`)
and `Option<int>` (extract `Some(int)`, return the original `None`).
The enclosing function must return the exact same ADT profile; a function
returning `int` or a different ADT cannot use it. The source is evaluated
once, the failure path reuses its original tagged allocation, and the
compiler does not convert `Err` or `None` into a panic. Ternary `? :`
remains a distinct expression operator. This does not yet support
generic ADTs or conversions.

Constructors are contextual: a typed function return, local binding,
assignment, or argument supplies the exact declared ADT type. For example,
`return Err("failure");` inside a `Result<int,string>` function.
Without such a contextual type, a standalone `Some(...)`, `Ok(...)`,
`Err(...)` or `None` is a type error. Both variants of a tagged ADT
must be covered by unguarded constructor-pattern arms of a
`match ... over`; guards cannot prove exhaustiveness, and duplicate
or wrong-family arms are rejected.

Each value is an immutable 16-byte record in the module's existing
fixed 1 MiB heap, with an i32 discriminant at byte 0 and a 64-bit
payload at byte 8. For the nested profile, the outer Some payload is
an i32 reference to the independently allocated inner Result record;
None has no payload. Both layers are checked before their payloads
are read, and both allocations use the existing quota checks. Allocation uses the same quota-checked object
allocator and panics 3 on exhaustion; values do **not** add capabilities,
imports, reflection, or a different guest ABI. Reference equality is
**not** silently used as value equality: `==` / `eq` and `!=` /
`neq` on ADTs are rejected until structural comparison semantics
are implemented. A stored `Err` or `None` never sets `panic_code`.

The checked-in `tests/fixtures/pass` and `fail` cases are compiled
and executed by both native and wasm32 compiler paths in CI. This work
does not update the pinned public playground compiler or lift the
syntax-preview labels.

### `trap!` and `trap` give a `Result<T, Error>`

`trap! expr` runs the operand once. A value or `Some(value)` becomes
`Ok(value)`, `None` becomes `Err` with the message "value is None", and a
thrown `Error` becomes `Err` with that same `Error`. An existing
`Result<T, Error>` passes through. `raise` and panics are not caught.
`T` is `int`, `bool`, `float`, `string` or `void`. `trap!?` and
`trap!` of a `Result<int, string>` are refused.

Plain `trap` means the same (atto-spec chapter 07). It gave an `Option` in
older versions, so a program with `val Option<int> r = trap f();` needs
`Result<int, Error>` now. New code writes `trap!`.

The compiler emits one private WebAssembly exception tag for ordinary throws.
The module neither imports nor exports it, and `trap` catches only that tag.
Exceptions of the host, unknown tags, memory exhaustion, cancellation and fatal
engine traps pass through. A module without throws or traps has no exception
section. Running a guest that has one needs an engine with WebAssembly
exception handling.

`tests/fixtures/pass/107-playground-trap-expression.atto` is the `trap` example
of the public playground. CI compiles and runs it.

## Where the syntax comes from

The compiler does not define any syntax of its own:

- **Syntax** follows the current AttoLang language specification and checked-in parser grammar. That includes binding forms, the `const mut` / `let mut` referent qualifier, statement terminators with implicit newline termination, condition `,` / `|`, and arity overloading.
- **`int`** is a signed 64-bit integer with checked arithmetic. Overflow, a zero divisor and a shift count outside 0..63 are ordinary errors that `catch`, `trap` and `recover` can handle, never a silent wrap (atto-spec `decisions/2026-12-22-arithmetic.md`). If nothing handles one, the module traps with its `panic_code`.
- **Spec:** normative language decisions are maintained in the current [atto-spec](https://github.com/atto-lang/atto-spec), including versioned feature contracts. The table here reports only this compiler profile, not a frozen cross-backend specification.

## Admitted subset

| Area | Admitted |
| --- | --- |
| Declarations | `[pub] fnc` / `routine` with `: T` or `-> T`; C brace bodies (`: T {}`, `: T -> {}`, `-> T {}`) or comma/`end` bodies (`-> T … end`, `-> T :: … end`); parameters `int a`, `int mut a`, `a: int`; arity overloads |
| Entry point | zero-argument `main` returning `int` or `void` |
| Generators (restricted) | One optional immutable `int` parameter, up to 16 persistent `int` locals and pure typed CFG `if`/`while`/`break`/`continue`, checked scalar arithmetic and computed `yield`; plus earlier canonical `CountTo`/limited lazy `yield*` profile. Owned fresh-handle `for ... in` and bounded guest-Wasm 65,536-step pull budgets. Borrowed objects, arbitrary effects, nested-scope binds and advanced cancellation remain gated. |
| Types | `int` (i64), `bool` / `boolean`, `float` / `f64` (IEEE binary64), `string` / `String`, `void` (return only) |
| Bindings | `val` / `const` / `let`, with `name: T`, `T name` or inferred; `const mut` / `let mut`; the immutable type-first form `int x = 7;` for exactly `int`, `bool`, `string` and `String` (Java `looksLikePrimitiveTypeFirstImmutableBinding`) |
| Statements | assignment, `return`, `if … then … elif/elseif/else if … else … fi` and the brace form closed by `fi`, `while … do … done` / `while … { }`, `loop { }`, C-style `for (…; …; i++)`, `break`, `continue`, `block { }`, `match` (below) |
| Expressions | Functional `|>` pipelines (`value |> named_fn |> named_fn(extra)`) lower to left-to-right ordinary calls, with the incoming value as the first argument; only named function stages are supported. `+ - *` on int and float, `/` with at least one float operand (an int operand widens, Java numeric promotion), `+` joining two strings, unary `- + !`, `< <= > >=` on numbers and on strings (Java `String.compareTo` order), `eq neq == != !eq` (strings by content), ternary `? :`, `,` (AND) and `\|` (OR) inside conditions, calls, `And` / `Or` / `Xor` |
| Literals | decimal ints; floats exactly as the Java lexer: `1.5`, `1e3`, `2E-3`, `1_000.25` (digits on both sides of `.`) |
| Strings | members `trim()`, `starts_with(s)`, `ends_with(s)`, `contains_literal(s)` (Java string member table); concatenation allocates on the bounded heap |
| Match | legacy `match [first] x  P -> { } … end` with `else`, and canonical `match x over on P -> { } … end` / `do match x over …` / `over { on P { } }`. Patterns: `_`, int and bool literals, a lower-case binding, `Enum.Variant` (LLVM design spelling); `when` guards on literals and `_`, evaluated only after the pattern matched. Unreachable arms and non-exhaustive matches are `E_MATCH`; a match whose arms all return is a definite return |
| Output | `stdio.print(x)` / `stdio.println(x)` for `int`, `bool`, `float` (Java `Double.toString`: `3.5`, `1.0E7`, `1.0E-4`, `NaN`, `Infinity`, `-0.0`), strings and objects (`P{a=1, b=true}`) |
| Classes | `[pub] define class Name as … end`. Fields of type int, bool, float, string or an enum: `T name: e`, `mut T name = e`, `let T name = e` (assignable in the constructor) and `name: T = e`, `final …`, `val`/`const` (fixed). One `constructor(…)`; instance methods `[pub] [fnc] name(…)`; `[pub] static fnc name(…)`, always called qualified as `Name.f(…)`. Construction is `new Name(…)` |
| Actors | `define actor Name as … end` or `actor Name … end`. State `let T name = e` (mutable; `T` is `int`, `bool`, `float` or `string`) and `val`/`const`/`final` (fixed), one `receive(ActorMail<int\|bool> mail): void` reading `mail.value` and `mail.sequence` (`susp receive` may `await`, see [TASK_ABI_V1](docs/TASK_ABI_V1.md#receives-that-wait)), and helper methods called as `self.f(…)`. Every actor, `define serial actor` included, reads and writes its state with `self.handle_state(critical-read \|s\| -> s.f)` and `self.handle_state(critical-write \|s\| -> { s.f = e; })`; a direct `self.field` is `E_SEALED`. A receive or method may declare `using state.read, state.write` after its return type; then each guard needs its effect (`E_EFFECT`). The specification requires the clause; leaving it out is still accepted here. `val r = spawn Name();` gives a copyable `ActorRef<Name>`, and `r.send(v)` enqueues mail. A spawn may name its supervisor, `spawn Name() under workers` or `spawn Name() with { supervisor = workers; }`; `workers` is the only one, and also what a plain spawn uses (`E_SUPERVISOR_SELECTION`). `spawn [serial] actor receives int as … end` spawns an actor without a name: the body is that of a named actor, it cannot use the variables of the function around it, and its reference cannot be passed on, because its type has no name |
| Structs, records | `define struct Name as T name; … end`, `define record …`, written `Name{field: value, …}`. Up to 8 fields of type int, bool, float, string, or an enum whose fields are plain values. Computed values stand in the order of the declaration. |
| Enums | `define enum Name as A B C end` and `Name.A` values compared with `eq`/`neq`. This spelling comes from an earlier LLVM design contract (`contracts/v1/design/enum_pattern_cases.json`). The Java parser does not admit it yet, and the fixtures record that |

### Confirmed callable body syntax (accepted by atto-spec #19)

The five declaration-body forms below apply to `fnc`, direct-call-only `routine`,
and inline instance methods (bare `method_name`, legacy `fnc method_name`
or `method method_name`). These are alternatives, not simultaneous overloads:

```atto
fnc five(): int { return 5; }
fnc five(): int -> { return 5; }
fnc five() -> int { return 5; }
fnc five() -> int let int x = 3, x + 2 end
fnc five() -> int :: let int x = 3, x + 2 end
```

C bodies retain explicit returns; outer Erlang-like bodies use commas between
statements and return their final expression, subject to the normal type,
ownership and control-flow checks. Neither style changes the other style's
terminators. A `->` after `: T` requires `{`. The `=>` fat arrow remains
for *callable type* declarations, not these function body headers.

Out-of-line `mtd` supports named receiver headers `(self: T)`,
`(T self)`, implicit `(T)`, `(T _)`, and explicit `(mut self: T)`
in the **target preflight**. The formatter contract prefers
`(self: T)` for named receivers, `(T)` for implicit receivers and
bare method names for inline instance methods.

For a file containing only local classes and functions, **immutable class
`mtd` receivers are executable**. The lowering reuses the full production
class parser, typechecker, and guest Wasm emitter; each method has the same
ABI and visibility as an equivalent inline method. `(mut self: T)` is
recognized but **fails with `E_UNSUPPORTED`** until mutable-self ownership
rules are implemented. Actor/namespace/import-linked receivers remain
syntax-only and must not acquire unverified synchronous dispatch.
Actor sealed-state restrictions remain unchanged. Executable support must
be backed by actual Rust/Wasm guest tests rather than syntax acceptance.

### Class and actor rules (checked against the Java reference)

- Members are private by default. A private field, method or static function is visible only to code inside its own class, which includes other instances of that class.
- Instance methods see a read-only `self`. Only the constructor assigns fields (`E_OWNERSHIP`), and fixed fields reject even that (`E_IMMUTABLE`).
- Objects move. `val b = a`, passing `a` as an argument and `return a` all transfer ownership. Using `a` afterwards is `E_MOVED`, and so is moving an outer object inside a loop. Field reads, method calls on `a` and printing `a` do not move it.
- Explicit prefix `borrow! owner` and `borrow! mut owner` admit lexical class loans with simultaneous immutable readers or one exclusive mutable writer; `copy! value` and `share! value` accept only verified immutable scalars; `take! owner` invalidates named locals. Parenthesized operands (e.g. `borrow!(owner)`) remain accepted for compatibility, but the formatter's canonical syntax omits grouping around a bare name. Owned class loans cannot escape by return, argument, assignment or take. A shared loan can be copied with `copy!!`, and a method called on a loan may return an object when every `return` in it provably gives a new one. Moves from loop-external locals are checked in every repeated position, including `while` conditions and `for` condition/update expressions; a `for` initializer executes once and may transfer ownership. This is a bounded native/browser Wasm subset, **not** generalized inter-actor sharing, mutable scalar loans, Arc, suspension, or callable lifetime inference.
- Actors are isolated. Their bodies cannot reach classes of their file, or enums that can hold an object or an array (`E_ISOLATION`). They can call its functions, and those it imports, if the function catches every error that can occur in it, and nothing it reaches has cleanup to run, waits, starts an actor or sends to one. Parameters and results are plain values, text, such an enum, `Option<int>` and the like, or arrays. Actor state is private and changes only through mail. It can be an `int`, `bool`, `float`, `string` or an enum of plain values.
- `spawn` takes no positional arguments and actors have no constructor (`E_ACTOR`). One actor per module may declare `init { int seed; }` with 1 to 32 `int` fields. Its `on_start()` begins with `const data = self.take_init();` and sets its one `int` field in a critical write. Each `spawn Name() with { init { seed = 1; } }` in `main` evaluates its values once, in source order. Such a module imports `actor_spawn_init(type, values…)` instead of `actor_spawn`, and `actor_init` takes the same values. A host keeps them to restart the actor. The playground host does not provide this import yet, so it refuses the module. `receive` is actor-local: it cannot be `pub`, takes exactly one `ActorMail<T>` and returns `void`.

The following are rejected, with the code shown:

- Removed `%`, `^` and `^^` give `E_UNSUPPORTED` with no artifact emitted.
- Condition `,` / `|` evaluate **both** boolean operands left-to-right (eager), including observable side effects.
- `int / int` is a double: `7 / 2` is `3.5`, `1 / 0` is infinity. Whole-number division is `Integer.div_trunc(a, b)`. Profiles without floating point reject `/` on two ints with `E_INT_DIVISION`.
- `|>` is functional composition only: receiver stages, actor pipelines and computed callees remain `E_UNSUPPORTED`; stage call arity and types are checked normally. `|` outside a condition gives `E_UNSUPPORTED`. Other backends must follow the current bitwise and stream operator specification.
- `f32`, sized integers, unsupported generic ADT instantiations, arrays and collections give `E_UNSUPPORTED_TYPE`. Admitted profiles are `Option<int>`, `Result<int,string>`, and `Option<Result<int,string>>`.
- `string + int` is `E_TYPE`, as in Java (no implicit conversion). `string.replace_literal`, `split_literal`, `is_identifier` and `is_route_segment` give `E_UNSUPPORTED`; unknown string members are `E_UNBOUND`.
- `maybe ... else ... end` remains reserved and rejected with `E_UNSUPPORTED` until typed matching and `defer` unwind semantics are compiled. A failed `?=` must not become `throw`, and `else` must not become `catch`.
- Enums can have fields: `define enum Level { Low, High { by: int, note: String } }`. A field is an `int`, `bool`, `float`, `string` or another enum. `Level.High { by: 1, note: "a" }` builds a value, `on High { by } -> …` reads it, and `eq` compares all fields. Such an enum is a value, like a string. An enum can have type parameters, `define enum Poll<T> { Pending, Ready { value: T } }`: write `Poll<int>.Pending` or `Poll.Pending with <T=int>`, or let the expected type or the fields decide. A field can also be an object, an array or the enum itself, as in `define enum Tree<T> { Leaf, Node { left: Tree<T>, value: T, right: Tree<T> } }`. The enum then owns its fields: building a variant takes them (`take! x` for a named object), `match x` lends them to the arm, and `match take! x` moves them into the arm. Such an enum moves like an object; `eq`, `copy!` and printing refuse it, and a class field, a suspending function or a ternary cannot hold or choose one yet. Methods in an enum give an error. An actor can use an enum without objects and arrays in its code; one without fields can also be its mail and its state.
- Match patterns other than the admitted scalar/enum patterns and v1 ADT constructor variants (`Some(x)`, `None`, `Ok(x)`, `Err(x)`) give `E_UNSUPPORTED`. Tuple and type patterns remain unsupported; wrong-family or non-exhaustive ADT patterns fail with typed diagnostics. Negative literal patterns, `1 | 4` alternatives and `name when …` remain `E_SYNTAX`.
- `switch`, value `match<T>`, imports, lambdas, non-v1 generic ADT instantiations, `for … of`, `try`, `defer`, abstract classes, inheritance, generic classes, static fields, enum variants with parentheses or explicit values, `spawn` inside actors, and calling actor methods directly all give `E_UNSUPPORTED`.
- Comparing object or actor references, a `self` value (`return self`), ternaries choosing between objects, and class-typed fields give `E_UNSUPPORTED`. Fields need an initializer, and field initializers must be constant expressions.

### Known divergences from the Java reference

These are recorded in fixtures and checked by the differential run:

- Binding the result of a void call. Java accepts it. Here it is `E_TYPE`, because a void call has no value.
- Conditions. `,` and `|` are eager here (PR #4); Java short-circuits. Fixtures pin Java's output with `// java: diverges` and `// java-stdout:` lines.
- An `int` where a `float` is required (`val f: float = 3;`, a float parameter). Java keeps the int and prints `3`; here it is `E_TYPE`.
- `let s = "";` then `s = s + "x"`. Java infers the singleton literal type `""` and rejects the assignment; here the binding has type `string`.
- Integer overflow. This subset throws an ordinary error on overflow; verify other backend behavior through executed parity tests.
- Object references. Java compares them by identity, but here comparison is not admitted yet.
- Object heap. Java has a garbage collector. Here objects come from a fixed 1 MiB bump heap, and exhausting it panics with code 3. An actor's heap is zeroed and reused after each receive; `main` never frees.
- Cross-actor output order. Different actors run concurrently in both runtimes, so lines from different actors may interleave in any order. Within one actor, mail is processed in FIFO order.

## Guest contract `atto.browser.guest.v2`

v2 extends v1. Every v1 guest is still a valid v2 guest.

- **Exports:** `main: () -> i64` (a `void` main returns 0) and `panic_code: mut i32` (1 = unhandled integer overflow; 2 = unhandled zero divisor; 8 = unhandled shift count error; 3 = heap exhausted; 4 = invalid generator handle/state; 5 = generator dispatch budget; 6 = logical stack exhausted: a call on a recursive cycle would exceed 1024 live recursive frames per `main` or receive invocation, the same quota as the Java backend. Only calls on a recursive cycle of the call graph are counted, so modules without recursion are byte-identical to before). `memory` is exported when strings, classes, **or actors** exist. Scalar-only actor modules export one bounded 64 KiB Wasm32 memory per instance; allocating classes or concatenating strings uses the existing fixed 16-page (1 MiB) memory. This is guest linear memory, not a suspended Wasm execution stack. A string value is an `i64` `offset << 32 | len` into that memory.
- **Imports:** only the ones used, from module `atto`: `print_i64(i64)`, `print_bool(i32)`, `print_str(i32, i32)`, `print_newline()` and `print_f64(f64)` (the host renders Java `Double.toString`; `tests/java-double.mjs`), plus, when the program spawns actors, `actor_spawn(i32 type) -> i32 ref` and `actor_send(i32 ref, i64 value)`. Scoped telemetry adds `trace_span_begin(i32 offset, i32 length) -> i64` and `trace_span_end(i64 token)` for compiled scope sites.
- **Actors:** a program with actors also exports `actor_init(i32 type)` and `actor_receive(i32 type, i64 value, i64 sequence)`, and carries a custom section `atto.actors` listing actor type names in type order. The host runs each spawned actor in its own instance of the same compiled module. Worker topology is a separate host concern; an upgraded tenant host can schedule multiple actor instances within one Worker. It calls `actor_init` once and then `actor_receive` once per message, in FIFO order with sequence numbers from 0. Actor state lives in that instance's globals, so actors share no memory. Bool mail is passed as 0 or 1. Text, and enums with fields, are passed as bytes: see [BYTE_MAIL_V1](docs/BYTE_MAIL_V1.md).
- **Determinism:** output is a pure function of the source. The native and wasm32 hosts emit byte-identical modules.

### Synchronous scoped spans

`using telemetry.span("checkout") as span { ... }` accepts one nonempty
string literal in a synchronous top-level function. The operation bytes are
passed to the host using the guest's exported `memory`. The compiler keeps
the token private and closes recorded scopes on fallthrough, return, `?`,
or escaping guest exceptions. Scope observers, suspension and control
transfers across an enclosing loop boundary require further lowering.

Bind a recorder per instance using the reference host
`runtime/scoped-telemetry.mjs`:

```js
import { createScopedTelemetry } from './runtime/scoped-telemetry.mjs';

const telemetry = createScopedTelemetry();
const guest = new WebAssembly.Instance(module, { atto: telemetry.imports });
telemetry.bindMemory(guest.exports.memory);
telemetry.setEnabled(true);
const result = telemetry.invoke(guest.exports.main);
const spans = telemetry.drain();
```

Hosts can supply the guest's other imports alongside the recorder. Recording
starts disabled. A disabled begin returns token zero, and end accepts zero
as a no-op. The host's `invoke` boundary retires any remaining frames after
a fatal Wasm trap, preserving the trap. The reference host records bounded
carrier-local receipts with parent token IDs.

## Compiler ABI v2 (wasm32 build)

The compiler has no imports and memory capped at 64 MiB. It exports:

- `abi_version()`, which returns 2
- `memory`, `input_ptr()` and `input_capacity()` (64 KiB)
- `compile(len)`, which returns 0 on success and 1 on a diagnostic
- `result_ptr()` and `result_length()`, which are 0 on error
- `error_ptr()`, a NUL-terminated `E_CODE: message`
- `error_line_number()` and `error_column_number()`

## Resource limits

Every limit fails closed with a diagnostic; none of them can trap the compiler.

| Limit | Value | Code |
|---|---|---|
| Source size | 64 KiB of UTF-8 | `E_SOURCE_LIMIT` |
| Tokens | 32,768 | `E_SOURCE_LIMIT` |
| Recursive nesting (parens, blocks, unary operators, ternaries, calls) | 128 levels | `E_NESTING` |
| Syntax-tree height, counting each link of an operator chain, each `.member` / `.method()` link and each `elif` arm | 256 | `E_NESTING` |
| Top-level declarations / parameters / locals per function | 1,024 / 32 / 1,024 | `E_SOURCE_LIMIT` |
| Members per class or actor; variants per enum | 256 | `E_SOURCE_LIMIT` |
| One string literal / all string data | 4 KiB / 32 KiB | `E_SOURCE_LIMIT` |
| Generated module | 1 MiB | `E_OUTPUT_LIMIT` |

The tree-height budget exists because `a + b + c + ...` is parsed in a loop
but produces a left-leaning tree that the checker and emitter walk
recursively; without it a 30 KB source exhausted the stack. The checker keeps
its recursive path (operators, member and method chains) in small
`#[inline(never)]` frames. At 256 levels every worst case, member and method
chains included, fits in 1.5 MiB of stack in a debug build (measured with
`examples/stackprobe.rs`), so `compile()` is safe on a default 2 MiB thread.

## Local owner permissions

The default build follows [chapter 27](https://github.com/atto-lang/atto-spec/blob/main/spec/27-implicit-const-and-const-mut.md) for ordinary local class owners and scalar arrays. A plain `let` allows replacing a binding. Use `let mut` when the program also writes through it. A fixed `val` owner permits interior writes under the same ownership checks as `const mut`.

```atto
define class Counter as
  pub let int n = 40;
  pub add(int by): void { set self.n <- self.n + by; }
end
pub fnc main(): int {
  let mut counter = new Counter();
  counter.add(2);
  return counter.n;
}
```

To build with the old writable `let` rule while retaining all three browser export groups, use

```sh
cargo build --locked --no-default-features --features browser-strict-export,browser-js-export,browser-index-export
```

Cargo combines features. Enabling `local-owner-permissions` on any dependency edge selects the current rule. See [the migration notes](docs/local-binding-permissions-phase1.md) for the binding table.

## Build and test

```sh
rustup toolchain install 1.85.1 --profile minimal --target wasm32-unknown-unknown
cargo test --locked
cargo build --locked --release --bin attoc
cargo rustc --locked --release --lib --target wasm32-unknown-unknown --crate-type cdylib -- -C link-arg=--max-memory=67108864
ATTOC=target/release/attoc node tests/conformance.mjs
# Optional Java reference differential (local only; the reference is private):
ATTO_JAVA=/absolute/path/to/verified/java-compiler-launcher ATTOC=target/release/attoc node tests/conformance.mjs
```

The fixture corpus is in `tests/fixtures/`:

- `pass/`: expected `main()` result and stdout
- `pass/`: a `// java: llvm-design` claim marks a spelling taken from the LLVM design contracts that Java must still reject. `// stdout-order: unordered` marks output from several concurrent actors, compared as a multiset of lines.
- `fail/`: expected diagnostic code, plus a `// java: rejects|accepts` claim
- `panic/`: expected panic code

`tests/conformance.mjs` checks the following:

- It compiles every fixture with the wasm32 compiler and executes every guest.
- It compiles 200 generated programs.
- It feeds the compiler 2,000 random inputs.
- It checks the nesting, tree-height and source limits, at and just over each budget.
- It feeds the compiler adversarial shapes (15,000-link chains, 30,000 unary operators, unclosed nesting) and requires a diagnostic, never a trap.
- It mutates every positive fixture at the token level (60 mutants each; set `ATTO_FUZZ=<n>` for more) and requires every accepted mutant to be valid Wasm and every rejection to carry a code and position.
- It checks recovery after an error.
- With `ATTOC` set, it requires byte-identical native output.
- With `ATTO_JAVA` set, it requires the Java reference to agree on exit status, stdout and acceptance for each fixture.


## Source-free actual guest execution receipt (experimental)

The repository's own CI already builds the real Rust compiler for WebAssembly,
compiles the positive and panic fixtures using that Wasm compiler, and
**executes their generated Wasm guests**. To make the evidence inspectable
without exporting source, the CI additionally:

- resolves its own numeric GitHub Actions **job ID** through the authenticated,
  fixed-repository GitHub API and generates a fresh attempt-specific nonce;
- requires every fixture to have passed before producing a receipt with the
  exact source HEAD/tree, run and attempt, job ID, SHA-256 of compiler Wasm,
  each source fixture and each emitted guest binary, plus observed output hashes;
- executes a concrete Wasm guest which prints `42` and returns `42`;
- starts a **separate Node process** that loads the exact compiler Wasm again,
  recompiles and re-executes that guest, and compares all witness digests/results;
- uploads only three files in a private GitHub Actions artifact named
  `atto-guest-evidence-<head>`: `guest-receipt.json`,
  `fixture-set.json` (case names and digests, no source), and
  `guest-stdout.bin` (the literal `42\n` witness).
  
The v1 guest receipt is shaped for the canonical Rust verifier in
`atto-compilers-parity-testing`: `run_id`, `run_attempt`,
`job_id`, `source_sha`, `tree_sha`, `case_sha256`,
`backend=wasm`, `feature=browser.compiler.guest.v1` and guest
execution counts.

**Evidence distinction:** this is a *source-owned executed guest test* with
a source-free **self-reported claim**. The second process proves that the test
runner really can execute the witness with the compiler bytes it built, but
does not independently attest the identity or integrity of the runner.
The artifact must be downloaded and hashed by an independent, authenticated
read-only verifier, with signed provenance and durable replay enforcement.
Therefore **NOT_CERTIFIED** is mandatory until those additional gates pass.
It is **not** five-backend parity; Java, LLVM, Forge, and .NET remain unproven by
this browser compiler CI alone.

CI fails closed if run/job identity resolution, witness execution, exact
checkout, or artifact upload fails. It does not mirror any private source
outside this repository.

## Repository ownership and contribution routing

**Belongs in this repository:** The Rust-authored compiler frontend/backend, its documented .atto subset, source-to-Wasm generation, native Rust tests, and wasm32-unknown-unknown compiler artifact for the playground.

**Belongs elsewhere:** JavaScript-hosted Wasm execution and native JavaScript API bindings (atto-runtime.wasm); native Wasmtime execution and strict AOT hosting (atto-source.wasmtime); direct JavaScript lowering (atto-source.js); website/deployment (atto-playground / atto-lang.github.io).

**Safety and verification boundary:** A compiler compiled to browser Wasm is not proof that its emitted guests use Wasmtime in a browser. Browser guests use WebAssembly APIs/Workers; native Wasmtime claims require separate native execution receipts.

Keep canonical AttoLang (`.atto`) semantics consistent with the language specification; migration-era behavior is not a feature-readiness claim.

Changes asserting compiler/runtime support must identify the exact source head, target, toolchain, executed positive and negative guest tests, and failure/unsupported status; an empty CI step list is **not executed**. Documentation records responsibility, **not** a claim of feature completion.

## Draft I/O direction shorthand (not general channel or stream execution)

The browser subset currently has a **draft**, unverified real-lowering profile
for standalone stdout writes only:

```atto
stdio.out << "effectful output";
writech stdio.out, "effectful output";
```

Both statements reuse the same typed `stdio.print` guest Wasm emission and
host import. This profile does **not** add any new guest ABI or a general
`Writable<T>`/channel runtime. It also does not append a newline.
Other channel/stream read or write targets and all `select` I/O arms continue
to fail closed with `E_UNSUPPORTED`. Runtime `const` read bindings fail with
`E_CONST_EFFECT`; use `val`/ `let` for effectful reads once supported.

Tests: `cargo test --locked --test io_shorthand`, then
`cargo build --locked --release --bin attoc` and
`ATTOC=target/release/attoc node tests/io_shorthand_guest.mjs`.
These are intended checks, not an assertion of passing CI. As of the draft
commit, source/private-carrier Actions have not reported executed test steps;
treat guest conformance as **NOT_EXECUTED** until a real run succeeds.
See [language spec](https://github.com/atto-lang/atto-spec/pull/32) and
[remaining implementation tracker](https://github.com/atto-lang/atto-source.rs/issues/180).


## Restricted source-compiled List<int> pattern guest candidate (draft PR #415)

This deliberately restricted Rust/Wasm backend profile compiles one immutable, locally declared fixed-size List<int> literal into an owned **guest heap allocation** with a checked length header and i64 cells. A single return match<int> on that local List supports leading/trailing bare rests, exact integer literals, underscores, immutable typed integer captures, a simple scalar capture guard, and an int addition result with required wildcard fallback. The checker enumerates no more than 32 statically bounded candidate starts; generated Wasm performs the actual comparisons and element loads. First matching witness is leftmost-shortest. A failed guard does not retry a later witness.

This is a **separate List<int> guest ABI** from draft immutable Array<int> work in Rust #111/#178. They must be reconciled before promoting general collections. No dynamic List, arbitrary iterator, mutation, actor transfer, borrow-view lifetime, pattern.of<T> compiler intrinsic, counted repetition, multiple internal rest wildcards, custom extractor, runtime interpreter, or library integration is implied. The standalone typed template parser remains **host reference only**; imported std.pattern templates still fail closed. This profile permits only a single source-local main with literal data and no user-defined List declarations/imports.

**Normal source checkout**: pin the 40-character original PR head before
running the proof. This mode requires the actual Git commit SHA to match:

```sh
ATTO_EXPECT_HEAD=<40-character-PR-head-SHA> bash scripts/verify-list-pattern-guest.sh
```

**Token-free private whole-tree carrier**: GitHub creates a *different commit
SHA* when source blobs are recreated in another repository. Record the original
source commit and its tree SHA **from the trusted source repository**, before
mirroring. Compare the carrier's entire Git tree (including paths, modes and
blobs) against that independently recorded original tree, not against a SHA
read back from the carrier itself:

```sh
ATTO_VERIFY_MODE=mirror \
ATTO_EXPECT_HEAD=<40-character-original-source-commit-SHA> \
ATTO_EXPECT_TREE=<40-character-original-source-Git-tree-SHA> \
  bash scripts/verify-list-pattern-guest.sh
```

Missing/malformed source provenance, a mismatched complete tree, an untracked
or ignored in-tree build input, an unverified gitlink/submodule, or a dirty
checkout fails **before** any compiler run. Run on a fresh checkout: even an
ignored prior `target/` directory is rejected by this proof mode. Mirror mode prints both the pinned
source commit and the distinct carrier commit; it never presents carrier commit
identity as a source commit proof. `ATTO_EXPECT_TREE` may also be set in
normal mode for defense-in-depth. Verify that the externally supplied tree SHA
really belongs to the declared original source commit; the isolated carrier
cannot independently authenticate a private upstream repository. **Do not copy
the upstream GitHub Actions workflow unchanged and let it check its own carrier
`github.sha`**: that source-mode workflow intentionally rejects runs outside
`atto-lang/atto-source.rs`. Create a separate restricted carrier workflow that
checks out the exact mirrored tree and invokes the script in mirror mode with
the previously trusted original source HEAD/tree SHA values. No tokens or
cross-repository checkout are needed.

`node --test tests/verify-list-pattern-proof.test.mjs` executes only negative
provenance guards in disposable repositories and deliberately makes Cargo
unavailable. It cannot establish compiler or guest success. The real proof
requires the clean exact commit or tree, executes all four Rust test binaries,
strict Clippy, the release `attoc` build, and compiled guest Wasm including
overflow/negative tests. If toolchain or test execution fails, there is no
PASS. See [List ABI reconciliation #434](https://github.com/atto-lang/atto-source.rs/issues/434)
before combining this matcher with the incompatible `List.of` factory/typed
empty storage in #425/#429.

Ten guest fixtures require actual Wasm execution with exit values 60, 0, 30, 7, 1, 3, 32, 11 (full-length standalone rest), 9 (empty exact List), and 13 (empty standalone rest); one additional guest must trap on checked i64 overflow (panic_code=1). Ten rejected sources must create no **new** artifact at absent output paths, including reserved captures and malformed adjacent rests. The CLI preserves an existing caller-owned output file unchanged on failed compilation, and the harness separately verifies that preservation. The Rust test suite covers empty Lists, standalone rests, the 16-atom budget, ill-scoped captures and max-sized collection matching. The Node suite also verifies imports=0 and an actual contiguous list header/cell payload in guest memory for nonempty Lists; an empty List has only a zero-length header and cannot be uniquely identified by scanning otherwise zeroed linear memory. **Prior exact-head guest proof passed at f49283ac; current-main integration requires fresh qualification.** Source Actions and checked alternate carriers previously had zero-step runner failures; no PASS can be inferred. Only source-compiled, independently executed guests justify enabling the profile in release builds.


<!-- shared-stdlib:begin -->
## Shared core, alloc and std source

Portable library code for this compiler is maintained once in
[atto-lang/atto-common-source/stdlib](https://github.com/atto-lang/atto-common-source/tree/main/stdlib)
and shared by every `atto-source.*` compiler. The target is that 50–80% of this
repository's `core`, `alloc` and `std` code comes from there
([plan](https://github.com/atto-lang/atto-common-source/blob/main/docs/STDLIB_SHARING_PLAN_V1.md)).

* **Write new portable library code in atto-common-source, not here.** That covers
  algorithms, data structures, policies, codecs and checked arithmetic written in Atto.
  This repository keeps only compiler-specific code: compiler primitive bindings,
  runtime adapters, backend-only exports (an `extension`) and workarounds for a
  language feature this compiler lacks (a `variant_reason` naming the feature).
* **Files listed in [`vendor/atto-stdlib/lock.json`](vendor/atto-stdlib/lock.json) are
  pinned copies.** Fix them in atto-common-source, then update the pin. CI rejects
  local edits to them.
* Before adding a library file, check whether atto-common-source already has it.
  Never copy a library file from another compiler. Move it to atto-common-source instead.

```sh
T=../atto-common-source/tools/atto-stdlib/Cargo.toml
cargo run -q --manifest-path "$T" -- --compiler . sync --upstream ../atto-common-source --revision <common-commit>
cargo run -q --manifest-path "$T" -- --compiler . check --upstream ../atto-common-source
cargo run -q --manifest-path "$T" -- --compiler . ratio --list 20   # shared fraction and largest local files
```

Pinned at atto-common-source `f3a44e2a`: 41 shared units, 57.2% of library code lines.
For extensions, variants and the lock format, see
[shared core, alloc and std source](https://github.com/atto-lang/atto-common-source/blob/main/docs/SHARED_STDLIB.md).
<!-- shared-stdlib:end -->
## Browser tenant worker artifact (experimental)

`atto_compiler::browser_worker::compile_browser_tenant(source)` compiles the existing AttoLang subset to real Wasm and reads the compiler-produced `atto.actors` custom section into a bounded actor-name list. It exposes `atto.browser.guest.v2` plus the `atto.browser.tenants.v1` worker envelope contract for bundlers targeting [atto-browser](https://github.com/atto-lang/atto-browser). The original `compile` ABI remains unchanged.

The browser host runs one Web Worker per tenant and may instantiate several actor-specific Wasm instances within it. This helper does not bundle workers or provide a security boundary; actual Wasm admission, capability grants, worker termination, and runtime conformance remain responsibilities of the host. Run `cargo test` for the manifest tests; no Rust execution proof is claimed until CI verifies the branch.

### Cross-tenant browser route v1 ABI

The browser host can deliver a tenant-authorized signed `i64` message to a live compiled actor. The **external** route payload is 8 little-endian bytes, decoded in the destination Web Worker and passed to the compiler-emitted `actor_receive(i32 type, i64 value, i64 sequence)` export. The broker, not the Wasm guest, controls target actor ID, generation, and capability validation. The Rust contract test `tests/browser_route_wire.rs` verifies the actual emitted Wasm receiver signature and signed wire representation.

This is **not yet compiler lowering for cross-tenant AttoLang `actor.send` expressions**: routing is initiated via the application-controlled `BrowserTenantClient.grant_route/send_route` API in `atto-browser`. `rt take` and `rt copy` in the host are `ArrayBuffer` transfer/copy modes and do not yet extend the compiler's ownership analysis across Web Worker boundaries.

### Native AttoLang source-level remote actor sending (experimental browser profile)

A narrow, typed `remote_actor(ActorType, slot)` expression yields an `ActorRef<ActorType>` without embedding any tenant token or browser route capability into Wasm. The actor type must be declared with a `receive(ActorMail<int>)` handler, and the slot must be a literal integer 1–16. Normal `.send(int)` compiles through the existing `atto.actor_send(i32 ref, i64 value)` guest import. The browser host interprets negative actor references as opaque, supervisor-bound remote slots; positive actor references remain local actors.

`tests/fixtures/browser/remote-actor-source-send.atto` defines a real `Sender` actor whose receive method calls `remote_actor(Counter, 1).send(mail.value)`. The application must explicitly grant and bind slot 1 using `BrowserTenantClient.grant_route()` and `bind_route()` before invoking the sender guest. `tests/fixtures/browser/remote-actor-receiver.atto` supplies an isolated receiver.

This v1 integration **does not yet provide per-send `Result<T,E>`, guest suspension, guaranteed delivery after crash, dynamic route acquisition, or compiler-checked cross-worker `rt take`/`rt copy`**. The supervisor returns a batch-level completion acknowledgement only after the destination handler finishes each send; failures restart the source tenant. This is an intentional, limited bridge, not full remote actor semantics.

### Typed host send receipts (not guest async yet)

`browser_worker::SEND_RECEIPT_PROTOCOL` identifies `atto.browser.send-receipt.v1`. `RemoteReceiptOutcome`, `RemoteReceiptCode`, and `RemoteReceiptHeader` give the Rust compiler/build tools typed metadata matching the JS host and Wasm admission contracts. `BrowserTenantArtifact.send_receipt_protocol` advertises the version. `processed` means handler completion; `rejected` means no delivery was dispatched; `unknown` indicates uncertain processing after dispatch. The final case must never be treated as a safe implicit retry.

**The emitted `actor_send` guest ABI still returns `void`, and `await remote.send_async(...)` is intentionally rejected.** Compiler-owned suspension frames, guest-visible `Result<int,string>`, per-send completion propagation and ownership checking across `await` are separate next milestones. The new tests enforce this limitation rather than pretending the feature exists.

## Compiler threads

`--pthreads=N` sets how many threads the compiler itself may use, from 1 to 256. The default is 4. It can stand anywhere before a `--`. The output is the same for every N, and a bad count stops with `E_PTHREADS` and exit status 2. It does not change how many threads the compiled program uses.

This compiler does all its work on one thread today, so every N gives the same build time. It takes the option so that one command line works for every Atto compiler.
