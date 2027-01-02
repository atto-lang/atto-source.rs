# Generated interfaces for scalar modules

`attoc` writes four interface files for one unit. Three are ratified in atto-spec
[`language/header-ratification-v1.md`](https://github.com/atto-lang/atto-spec/blob/main/language/header-ratification-v1.md).
The fourth, `.attoi`, follows
[`proposals/generated-semantic-interfaces-v1.md`](https://github.com/atto-lang/atto-spec/blob/main/proposals/generated-semantic-interfaces-v1.md).
Each command prints one file to stdout:

```sh
attoc --emit-header=atto --unit core/cmp stdlib/core/cmp.atto > cmp.attoh
attoc --emit-header=c    --unit core/cmp stdlib/core/cmp.atto > cmp.atto.h
attoc --emit-abi         --unit core/cmp stdlib/core/cmp.atto > cmp.attoabi
attoc --emit-interface   --unit core/cmp stdlib/core/cmp.atto > cmp.attoi
```

`--unit` is the logical name of the unit, not a path. It defaults to the module
name. A file without `define module` must pass it. When the file declares a
module, the last part of the unit must be the module name.

## What is covered

Every public function whose parameters and result are `int` or `bool`. Functions
are sorted by name. `int` becomes `int64_t`. `bool` becomes C `bool`, so C
converts any other value to 0 or 1 at the call. The C symbol is
`atto_<unit with _ for />_<function>`, for example `atto_core_cmp_compare`.

Two different units can spell the same symbol (`a/b` with `c`, and `a` with
`b_c`). Whoever ships several units together must check for duplicates.
atto-common-source does.

The profile name is `atto-header-module-scalar-v1`. It is separate from
`atto-header-v1` in atto-source.rust, which describes a single `main`.

## `.attoi`

`.attoi` is the semantic interface: what an Atto caller may rely on. `.attoabi`
describes the compiled side instead, so C symbols, the calling convention and
machine types appear only there.

Each function lists its generics, parameters in order (name, type, ownership,
default), result, thrown errors, and whether it suspends or may trap. An empty
list or `false` is a checked fact, because a unit that has the feature is
rejected. `not_covered` names what was not checked: the package identity, which
bodies a caller may have embedded, and when a call traps.

`api_sha256` is SHA-256 of `atto-semantic-interface-scalar-v1`, a zero byte, and
every byte before the last line. It changes only when the interface changes. It
does not say who produced the file, so it must not admit a cached build alone.

The owner chose the `.attoi` suffix on 2026-12-31. atto-spec has not ratified an
encoding yet. This JSON is a candidate, named by its `format` field.

## What is an error

An export is never left out. The command writes nothing to stdout and exits with
status 1 when the unit has any of these:

| Code | Cause |
| --- | --- |
| `E_HEADER_GENERIC` | a generic public function |
| `E_HEADER_TYPE` | a parameter or result that is not `int` or `bool`: classes, closures, `Future`, `Option`, strings, floats, `void`, or an ownership marker |
| `E_HEADER_EFFECT` | suspension, generators, `throws`, output, heap or string use, throw or trap |
| `E_HEADER_EXPORT` | any declaration that is not a function, an annotation, package visibility, a default value, an overload, or `main` |
| `E_HEADER_UNIT` | a missing or invalid unit name, an import, or more than one module |
| `E_HEADER_MISMATCH` | the checked signature differs from the declaration |

The unit must also pass the ordinary checker, whose own diagnostics are reported
unchanged.

## What stays the same

The files depend only on the unit name and its public signatures. They contain no
path, hash of the source text, compiler version or date. A change to a body, a comment, a
private function or the declaration order leaves all four byte-identical.
Parameter names are part of the interface, because Atto calls can name arguments.

## Limits

- `.attoh` and `.attoi` cannot be imported yet. None of the files is a cache key or a proof.
- Units with actors are rejected. These files do not describe actor messages, actor state or hot upgrades.
- `attoc` emits Wasm, so it does not build the native library behind the C
  header. `attoc-c` in atto-source.c does.
- `may_trap` is always listed. Checked arithmetic can overflow, and the generator
  does not try to prove otherwise.

Run the tests with `cargo test --locked --test generated_interface`.
