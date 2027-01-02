# Atto programs with classes, compiled to WebAssembly

`atto-nominal-wasm` compiles programs that use classes, interfaces, generics and modules. It is
separate from the browser compiler in `src/`, shares no code with it and does not change it.

```sh
cargo run --manifest-path nominal/wasm/Cargo.toml -- program.atto -o program.wasm
node nominal/run.mjs program.wasm
```

`run.mjs` prints the value `main` returns. Add `--text` instead of `-o` to read the generated code.

`--emit-borrow-report program.atto --out report.jsonl --compiler-git-sha SHA` writes what the checker decided about
ownership, without compiling. atto-borrow-checker.rs compares it with the expected answers (`run.sh rs-nominal`).

| Folder | Contents |
| --- | --- |
| `wasm/` | The code generator, its runtime for memory, arrays and strings, and the tests |
| `attoassembly/` | A second code generator, for actors only |
| `frontend/nominal_shared/` | Parser and checker, a copy from atto-source.llvm |
| `frontend/src/` | The one file outside that folder the checker includes, also unchanged |
| `stdlib/` | The five library files the checker embeds, also unchanged copies |

The checker is written in atto-source.cranelift; the LLVM compiler uses the same copy. So a program
is accepted here exactly when those compilers accept it, apart from the list below. All three copies
come from atto-source.llvm at `daa364c893997e7d77a26b0a58df242d4b1bffba`. Fix the checker there, not here.
This checkout also applies the ownership and loop change from LLVM PR #2985 and the subsequent task and closure changes to the four affected frontend files. The following commands reproduce the
import in a temporary checkout of atto-source.llvm and verify the copies. Run
them from the root of the Rust repository with both LLVM commits available.

```sh
llvm=../atto-source.llvm
tmp=$(mktemp -d)
git -C "$llvm" worktree add --detach "$tmp" daa364c893997e7d77a26b0a58df242d4b1bffba
git -C "$llvm" diff a1d5eca267b0afbccda186815b5e03d2f16c7f65 1c69486402be14c45f8bfadf496c4b582dae8e13 -- frontend/nominal_shared/src/frontend/nominal.rs | git -C "$tmp" apply
git -C "$llvm" diff 1c69486402be14c45f8bfadf496c4b582dae8e13 3acd215a95a545b6da7c1f52d6480a47241738c6 -- frontend/nominal_shared/src/frontend | git -C "$tmp" apply -C1
diff -r -x target nominal/frontend/nominal_shared "$tmp/frontend/nominal_shared"
cmp nominal/frontend/src/primitive_spelling.rs "$tmp/frontend/src/primitive_spelling.rs"
git -C "$tmp" restore frontend/nominal_shared/src/frontend
git -C "$llvm" worktree remove "$tmp"
```

`diff` must report one line: `build.rs` reads the vendored standard library from `../../..`, because this
copy is one folder deeper. That library is smaller here than in atto-source.llvm, so importing one of the
files it lacks is refused here.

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

## Actors as AttoAssembly

```sh
cargo run --manifest-path nominal/attoassembly/Cargo.toml -- actors.atto -o folder
```

`atto-nominal-attoassembly` is a second code generator behind the same checker. It writes one version 7
[AttoAssembly](https://github.com/atto-lang/atto-assembly) module for each actor of the program, and `actors.tsv`, which
lists them. Use `--text` instead of `-o folder` to read the code. An AttoAssembly backend compiles the modules to native code for a
tenant VM. This is experimental: no Atto host accepts AttoAssembly from strangers yet.

- It takes actors with `int`, `bool` and plain enum messages, replies and state, or classes with one such
  field. They may use functions, loops, conditions, errors, cleanups, enums with fields, `Option` and `Result`, also in each other,
  and start, message and stop general actors.
- `catch` takes what is thrown and every fault of arithmetic, here or in a function that is called. The handler cannot look at
  the error yet, and an error that something may catch has to be made of constants.
- `trap!` and `trap!?` work, and `match` can take the value, but not look at the error. An enum with fields can be in the state of a
  general actor, but not in a message yet, and an enum with an `Option` in a field is refused. The checker takes no `Option`
  in the state.
- Such a value takes one of the 16 places for its case and one for each int, bool or plain enum in it. Cases share places.
- A message is eight little-endian bytes for an `int` or an enum and four for a `bool`, without the frame
  the WebAssembly modules use.
- A turn that fails leaves no trace, and the actor restarts with the state of the turn before.
- Everything else is refused by name with `E_NOMINAL_ATTOASSEMBLY_UNSUPPORTED`: strings, arrays, `double`,
  other objects, `init`, `on_start`, `tear_down`, `await`, references in messages, and recursion, unless a function returns
  the call of itself outside `try` and `defer`. `main` is not compiled.
- The format allows 16 values at a time in one function, 16 functions, and 4,096 steps with all calls expanded. A program that
  needs more is refused with `E_NOMINAL_ATTOASSEMBLY_LIMIT`.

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

`cargo test --manifest-path nominal/attoassembly/Cargo.toml` compares random actors with an evaluator of the language. With
`-- --ignored`, a checkout of atto-source.llvm in `ATTO_LLVM_SOURCE` and a C++17 compiler, it also runs `tests/cases.tsv` in the real
tenant VM, with both AttoAssembly backends.


## Suspended nominal guests

The standalone Node host uses WebAssembly JSPI for timers and task waits. It
queues a compiled task with its captured values and returns a single-use
future handle. Node 24.21.0 was used for local replay. A synchronous module
needs no JSPI imports. Task records cross the boundary as scalar or text
fields. Actor, channel and socket capture, throwing task bodies and arbitrary
awaitable operations remain outside this profile. The browser compiler has
its own frontend and host. These results only describe nominal Wasm.

### Local serial requests

Standalone Wasm also supports stateless serial request actors with one
nominal UnaryRequest protocol, an explicit ActorMail handler and no
initialization or retirement hooks. The actor turn runs synchronously in
the module. An ask returns its own receipt, which can be awaited later.
A successful staged reply commits when the turn returns. A missing reply
or an aborted turn yields an error. A stopped actor refuses new requests.

Use `target.ask(message)` or `target.request(message)` and
`mail.reply(value).unwrap()` or `mail.respond_with(value).unwrap()`.
The receiver cannot suspend. The standalone implementation supports
awaiting completion after stop. Waiting on a live target without a runnable
producer traps. Stateful actors, worker selection, timers inside actor turns and concurrent
scheduling require additional lowering. This profile is separate from
the tenant VM ABI.
