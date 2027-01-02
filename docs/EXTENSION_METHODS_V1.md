# Extension methods v1

Implements part of [atto-spec extension methods v1](https://github.com/atto-lang/atto-spec/pull/1076) (S-69).

```atto
extension mtd (int self) add_twice(int amount): int {
    return self + amount + amount;
}

pub fnc main(): int {
    return 20.add_twice(11); // 42
}
```

An extension is a static function with method-call syntax. `src/extension_methods.rs` rewrites the header into an ordinary `fnc` with a name that source code cannot spell. The checker looks for it only after the receiver's own members, then emits a direct call, so purity, escape and ownership checks treat it like any other function.

**Supported:** `int`, `bool` and `string` receivers, declared in the calling file or imported from a relative file. Package mode also supports classes and structs imported from another file.

An extension cannot take the name of a built-in member. For `string` that includes members this compiler does not lower yet, such as `split_literal`, so that adding one later cannot change what a program means.

## Imports

```atto
import extension is_even, add_twice as plus from "./ints.atto";
import namespace ints from "./ints.atto";

pub fnc main(): int {
    if 20.is_even() { return 20.plus(11); }
    return ints.add_twice(20, 11); // the receiver is the first argument
}
```

- An extension is active only in the file that declares it and in files that name it with `import extension`. A namespace import or a transitive import activates nothing.
- Extension names have their own table, so a function and an extension can share a local name.
- Two active extensions with the same receiver and name reject with `E_DUPLICATE`, even if neither is called.
- One file can export constants, functions and extensions, and one `import` statement can select all three. The browser's transitive project linker does not link constants yet, with or without extensions.
- Package mode (`--package`, `--package-root`) follows the same rules between the files of one package.
- The file linker merges files into one program, so it records each import against the importing file. The checker then looks up a call in the scope of the function that contains it.

## Classes and structs

```atto
import class Point from "./shapes.atto"; // a struct: import type Point from ...

extension mtd (Point self) doubled(): int { return self.x * 2; }
extension mtd (mut self: Point) move_by(int n): void { self.x = self.x + n; }
```

- The class or struct must come from another namespace. Files without a `use namespace` header share the namespace of their folder. For your own class, write an ordinary `mtd`; an extension rejects with `E_EXTENSION_OWNED`.
- The receiver is always lent, never given away. `(Point self)` only reads. `(mut self: Point)` may write, and the caller needs a writable value.
- Method syntax lends the receiver without a marker. A qualified call to a `mut` extension writes the loan: `points.move_by(borrow! p, 3)`.
- The body has no access to private members. A private member's name is free for an extension to use.
- Only package mode can import a class or struct, so the plain file linker and the browser project linkers do not support these receivers.

### Importing a struct

```atto
// shapes.atto
use namespace shapes;
define pub struct Point as int x; int y; end

// main.atto
import type Point from "./shapes.atto";
extension mtd (Point self) sum(): int { return self.x + self.y; }
pub fnc main(): int { return Point{x: 40, y: 2}.sum(); }
```

- `import type` accepts only structs, and `import class` only classes. The wrong one rejects with `E_IMPORT_KIND`.
- A struct is a value. Assigning it moves it, and `copy!!` makes an independent one. A `mut self` extension changes the caller's own value through the loan.
- A literal such as `Point{y: 2, x: 40}` can name its fields in any order if every value is a literal or a name. Computed values must follow the declaration order, so that they run in the order they are written; otherwise the literal rejects with `E_UNSUPPORTED`.

## Rejected for now

| Form | Diagnostic |
| --- | --- |
| `import extension` from another package (`from pkg "..."`) | `E_UNSUPPORTED` or `E_SYNTAX` |
| `import extension` through the single-source API, which cannot load files | `E_UNSUPPORTED` |
| Enum and record receivers, which cannot be imported from another file yet | `E_UNSUPPORTED` or an import error |
| Receivers from the entry file's own namespace, used by a file in another namespace | `E_UNSUPPORTED` |
| Generic, generator, suspending or omittable-parameter extensions | `E_UNSUPPORTED` |
| Calls from inside an actor to an extension of its own file, or to an imported one that does more than compute and print | `E_ISOLATION`, as for any function |

`self` cannot be captured by a lambda in an extension body.

Fixtures are in `tests/fixtures/extension-methods-v1`. `cargo test --test extension_methods` checks diagnostics. `node tests/extension_methods_guest.mjs`, `node tests/extension_imports_guest.mjs <attoc> <atto_compiler.wasm>` and `node tests/extension_package_guest.mjs <attoc>` run the accepted programs as real guests.
