# Extension methods v1, slice 1

Implements part of the proposed [atto-spec extension methods v1](https://github.com/atto-lang/atto-spec/pull/1076) (S-64). The rules are still under review there.

```atto
extension mtd (int self) add_twice(int amount): int {
    return self + amount + amount;
}

pub fnc main(): int {
    return 20.add_twice(11); // 42
}
```

An extension is a static function with method-call syntax. `src/extension_methods.rs` rewrites the header into an ordinary `fnc` with a name that source code cannot spell. The checker looks for it only after the receiver's own members, then emits a direct call, so purity, escape and ownership checks treat it like any other function.

**Supported:** `int` and `bool` receivers, declared and called in the same file.

**Rejected for now:**

| Form | Diagnostic |
| --- | --- |
| `import extension` | `E_SYNTAX` from `attoc`, `E_UNSUPPORTED` from the single-source API |
| Declaring an extension in a file that imports functions (`mtd` has the same limit) | `E_TOPLEVEL` |
| Importing a file that declares an extension | `E_UNSUPPORTED` |
| `string` and other receiver types | `E_UNSUPPORTED` |
| Generic, generator, suspending or omittable-parameter extensions | `E_UNSUPPORTED` |
| Calls from inside an actor | `E_ISOLATION`, as for any file-level function |

`self` cannot be captured by a lambda in an extension body.

Fixtures are in `tests/fixtures/extension-methods-v1`. `cargo test --test extension_methods` checks diagnostics, and `node tests/extension_methods_guest.mjs` runs the accepted programs as Wasm and JavaScript guests.
