# Atto programs with classes, compiled to WebAssembly

`atto-nominal-wasm` compiles programs that use classes, interfaces, generics and modules. It is
separate from the browser compiler in `src/`, shares no code with it and does not change it.

```sh
cargo run --manifest-path nominal/wasm/Cargo.toml -- program.atto -o program.wasm
node nominal/run.mjs program.wasm
```

`run.mjs` prints the value `main` returns. Add `--text` instead of `-o` to read the generated code.

| Folder | Contents |
| --- | --- |
| `wasm/` | The code generator, its runtime for memory, arrays and strings, and the tests |
| `frontend/nominal_shared/` | Parser and checker, a copy from atto-source.llvm |
| `frontend/src/` | The one file outside that folder the checker includes, also unchanged |
| `stdlib/` | The five library files the checker embeds, also unchanged copies |

The checker is written in atto-source.cranelift; the LLVM compiler uses the same copy. So a program
is accepted here exactly when those compilers accept it, apart from the list below. All three copies
come from atto-source.llvm at `87288a8c206f0eb67b7db3bf67ed76d3ec749c14`. Fix the checker there, not here.
To verify the copies:

```sh
diff -r nominal/frontend/nominal_shared <atto-source.llvm>/frontend/nominal_shared
cmp nominal/frontend/src/primitive_spelling.rs <atto-source.llvm>/frontend/src/primitive_spelling.rs
```

## Actors for a tenant VM

```sh
cargo run --manifest-path nominal/wasm/Cargo.toml -- --tenant-vm [--state-bytes 16384] actors.atto -o actors.wasm
```

This compiles every actor of the program, not `main` alone, to a module that runs inside a tenant VM. The VM
runs several tenants in one process and trusts nothing the module does. A message is a class, an enum, a
union, a string, an array, a number or a reference to another actor.

- Messages, replies and `init` arguments are the MessagePack frames other Atto compilers write. The module
  reads and writes them in its own memory, so the host only copies bytes. Anything that is not exactly one
  expected message is refused before the actor sees it.
- Each message is one turn. Between turns only the state is kept, as at most `--state-bytes` bytes. All other
  memory is cleared, so an actor does not grow with the number of its messages.
- A turn that fails leaves the state of the turn before it. `on_start` runs again after that.
- A running actor can get another version of its code, if both modules name the same type for its state and take the
  same messages. `on_start` does not run again then. The VM of atto-source.llvm does this.
- The custom section `atto.tenant.actors.v1` lists the actors, and the type and shape of every message.
  `src/tenant.rs` describes the functions the host calls.
- `upgrade from` and `downgrade to` blocks of a general actor become `atto_migrate_n`, which rewrites the saved state for
  another version. Fields that both versions have, and new ones with a literal, need no block. An actor with an array in
  its state cannot change its fields yet, and neither can one that answers requests.

Refused by name: `await`, `tear_down`, printing, clocks, channels, and streaming or HTTP actors. The sequence
number that `send` returns is always 0.

Compiling a program this way does not make it safe to run code from strangers. That also needs the VM, and no
Atto host accepts untrusted code yet.

## What it does not do

- Tasks, `await`, HTTP, files and other host input, `process.unique_id` and printing to stderr are refused
  with `E_NOMINAL_WASM_UNSUPPORTED`, but only when `main` can reach them. So are actors, except with
  `--tenant-vm`.
- A `double` is calculated, compared and kept like in the native compilers, but printing one or turning one
  into text is refused with `E_NOMINAL_WASM_UNSUPPORTED`.
- Objects and strings are not freed while the program runs. An array's old element storage is reused.
  A program that needs more than 256 MiB traps at once: `catch`, `finally` and `defer` do not run.
- A caught error cannot be kept across an `await`.
- The native runtime stops at 512 nested calls. Here the limit is the engine's own stack.
- Without `--tenant-vm`, the module exports only `main` and `memory`.

## Tests

`cargo test --manifest-path nominal/wasm/Cargo.toml` needs Node. The expected output in
`wasm/tests/programs/*.out` was written by the native LLVM compiler for the same source.
`wasm/tests/tenant.mjs` is a small tenant VM with its own MessagePack code. It sends every shortened frame,
and every frame with one changed byte.
