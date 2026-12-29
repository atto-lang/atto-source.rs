# Verified import guests

The Rust browser compiler can link bounded Wasm guests from immutable package
snapshots. The host must authenticate the expected name and lock digest
independently. Reading the expected digest from the downloaded lock would let a
replacement package authorize itself.

## Source domains

| Atto clause | Host input |
| --- | --- |
| `import http from pkg org.example.database;` | A verified registry snapshot |
| `import http from pkg:zed '@example.database';` | A verified snapshot with the exact scoped name |
| `import http from path './libs/db';` | A descendant package pinned relative to a host-selected project root on Linux |
| `import http.* as api from www 'https://example.com/lib';` | A verified offline snapshot pinned to this exact URL |

Use `FrozenRegistry::verify` for registry packages. For a local root,
`LocatedPackage::load_root` reads the child package's `.atto.pkg.lock`,
`.atto.pkg.toml` and only its locked source files. It opens each component
relative to a directory descriptor and rejects symlinks. Use
`LocatedPackage::verify_https` for bytes acquired separately by the host.
This API never fetches URLs or follows redirects. Both constructors verify
the lock and manifest before producing a package usable by
`compile_located_guest`. The host supplies registry packages and located
packages separately. Duplicate names or locators are errors.

Namespace files are joined in sorted logical path order. Only public members
are selectable. Dotted identities require exact namespace names. The older
slash-based registry fixtures exercise a separate compatibility spelling.
These APIs do not authenticate domain ownership or publisher signatures.

## Scoped implementations

`named_impl_guest::compile_scoped_source` accepts explicit named implementation
imports and executable blocks for one checked integer receiver and one
zero-argument method. The caller supplies an authenticated export view,
a checked registry, receiver representation and independently verified provider
pins. The lexical planner selects providers in source order.

```atto
import impl Json as J from pkg org.foo.model;
import (impl Xml) from pkg:zed org.foo.model;

block {
    use impl J;
    let json = customer.serialize();
}
block {
    use impl Xml;
    let xml = customer.serialize();
}
```

The harness executes up to 16 calls and returns the final scalar observation.
Earlier traps remain observable. It rejects init execution and receiver
shadowing. General method inference and ownership MIR integration remain open.

## Reproducing the additional checks

Run `bash scripts/check-import-prerequisites.sh ../atto-common-source ../atto-platform-conformance`
with local Git repositories containing the revisions named in the script.
It verifies pinned blobs and the 3,969-case actor corpus, builds the C++20
frame planner and runs the nine otherwise ignored tests with Cargo and Node.
