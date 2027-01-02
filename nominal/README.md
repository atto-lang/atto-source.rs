# Atto programs with classes, compiled to WebAssembly

`atto-nominal-wasm` compiles programs that use classes, interfaces, generics and modules. It is
separate from the browser compiler in `src/`, shares no code with it and does not change it.

```sh
cargo run --manifest-path nominal/wasm/Cargo.toml -- program.atto -o program.wasm
node nominal/run.mjs program.wasm
```

`run.mjs` prints the value `main` returns. The program can read and write only the files that options name, such as
`--allow-read=data,settings.txt --allow-write=out`. `files.mjs` has the rules, which are those of the native programs.
It can read only the environment variables that `--allow-env=HOME,APP_*` names, see `env.mjs`.
Add `--text` instead of `-o` to read the generated code.

`--emit-borrow-report program.atto --out report.jsonl --compiler-git-sha SHA` writes what the checker decided about
ownership, without compiling. atto-borrow-checker.rs compares it with the expected answers (`run.sh rs-nominal`).

| Folder | Contents |
| --- | --- |
| `wasm/` | The code generator, its runtime for memory, arrays and strings, and the tests |
| `attoassembly/` | A second code generator, for actors only |
| `frontend/nominal_shared/` | Parser and checker, a copy from atto-source.llvm |
| `frontend/src/` | The one file outside that folder the checker includes, also unchanged |
| `stdlib/` | The ten library files the checker embeds, also unchanged copies |
| `nominal-compiler/` | The one program that the checker's own tests include, also an unchanged copy |

The checker is written in atto-source.cranelift; the LLVM compiler uses the same copy. So a program
is accepted here exactly when those compilers accept it, apart from the list below. All three copies
come from atto-source.llvm at `e51b871d365a9b2da2b0aa5dc8b695fca7f194e5`. Fix the checker there, not here.
To verify the copies:

```sh
diff -r nominal/frontend/nominal_shared <atto-source.llvm>/frontend/nominal_shared
cmp nominal/frontend/src/primitive_spelling.rs <atto-source.llvm>/frontend/src/primitive_spelling.rs
```

`diff` must report these only: `build.rs` reads the vendored standard library from `../../..`, because this copy is one
folder deeper, and a few parts say how the AttoAssembly generator takes values apart: `widths_with_errors` in `nominal.rs`, with
`ErrorLayout` in `nominal_error.rs` and `Layout` in `nominal_interface.rs`, and `starts_again` in `nominal.rs`. In
`nominal_mail.rs` a lowered `match` ends with its last arm, so that helpers with one can stand in `a ? b : c`; `nominal_purity.rs`
has the test (atto-source.cranelift #1515). Layouts say what a function value, a kept call or an object behind an interface can
be: node kind 12 in `nominal_actor.rs`, with `Record` in `nominal.rs`, `nominal_held.rs` and `nominal_function.rs` (#1518 there). A new copy has to keep all this, unless LLVM has it by then.

`src/event_sourced_reader/` is only here, and `Cargo.toml` and `Cargo.lock` lack one dependency (`src/lib.rs` names the folder). In LLVM the checker uses the
`event_sourced` module of `frontend/`, which is a whole compiler. This folder has that module and the two it needs. `SOURCE` names
their commit, and this must print nothing:

```sh
for file in diag lexer event_sourced; do
  sed -e '/^#\[cfg(test)\]$/,$d' -e 's/^use crate::/use super::/' <atto-source.llvm>/frontend/src/$file.rs |
    cmp - nominal/frontend/nominal_shared/src/event_sourced_reader/$file.rs
done
```

The vendored standard library is smaller here than in atto-source.llvm, so importing one of the files it lacks is refused here.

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
  another version. Fields that both versions have, and new ones with a literal, need no block. An array
  is carried whole, and a new one has no elements. An actor that answers requests cannot change its fields yet.

- A receive can wait for files of `std.fs`, in any function that it calls, also in function values, kept calls and methods behind an
  interface. What the code needs again is kept with the state. A function value that can keep one of its own type cannot be.

Refused by name: `await` of anything else, `tear_down`, printing, clocks, the environment, channels, `durable` actors, `self.send`, and streaming or HTTP actors. The sequence
number that `send` returns is always 0.

Compiling a program this way does not make it safe to run code from strangers. That also needs the VM, and no
Atto host accepts untrusted code yet.

## Actors as AttoAssembly

```sh
cargo run --manifest-path nominal/attoassembly/Cargo.toml -- actors.atto -o folder
```

`atto-nominal-attoassembly` is a second code generator behind the same checker. It writes one
[AttoAssembly](https://github.com/atto-lang/atto-assembly) module for each actor of the program, version 9 if the actor has
to do with strings and otherwise version 8, and `actors.tsv`, which
lists them. Use `--text` instead of `-o folder` to read the code. An AttoAssembly backend compiles the modules to native code for a
tenant VM. This is experimental: no Atto host accepts AttoAssembly from strangers yet.

- Messages, replies and what an actor is started with are made of `int`, `bool`, `String`, enums, `Option` and objects of them, also
  inside each other. A message and `init` can have references to actors too. Each `int`, `bool` and case is one word, a
  missing value takes the room of a present one, and there can be 16 words.
- A reference travels as a word of its own kind, which a program cannot make from a number. If an enum has a reference in one
  case where it has a number in another, the message has a word for each, and the references come last.
- A string is a word too, and its bytes come behind the words. Everything the language does with strings is there, except
  a `double` as text.
- The elements of an array are `int`, `bool`, `String`, enums, `Option` and `Result` of those, and objects made of them. An
  index that is not there is a panic, so no `catch` sees it. A message, a reply and what an actor is started with can
  have arrays as fields of their object; the elements travel behind the words, and a turn fails before it begins if they are
  not what the type says. The state can have arrays of `int`, `bool` and enums without fields. Inside
  a turn an array can also hold arrays, at any depth and in objects, but a loop that uses such an array keeps all memory until
  the turn ends. No array can hold references.
- The strings and arrays of one turn have 64 KiB, with all that it makes on the way, those in the state 16 KiB, and those of a start
  16 KiB. `--turn`, `--state` and `--start` change that. Every round of a loop gives back what nobody can reach any more.
  A turn that needs more fails, and its actor restarts.
- The state is made of `int`, `bool`, `String` and, in a general actor, enums with or without fields and `Option`s of these,
  which start as `None`. In a general actor it can have references to actors too, but not in an enum that has a number in
  the same place. Then all places that start, receive or read an actor have 15 slots together, with one for each reference
  in the state.
- They may use functions, loops, conditions, errors, cleanups and `Result`, and start, message and stop general actors. An
  object never changes, and functions take and return copies of it.
- `init` and `on_start` run before the first message, and `on_start` also after a restart. Then it does not touch the fields
  that only it gives a first value. A start that fails is tried again before the next message.
- `catch` takes what is thrown and every fault of arithmetic, here or in a function that is called. The handler, and whoever
  has the error of a `Result`, can read its code, its message and the fields of its class. Only then does an actor need memory
  for that.
- A variable cannot get another reference to an actor, nor can a function return one: each place that starts an actor has one
  slot for it, or chooses one that nobody uses if the state has references.
- A message starts with eight bytes that say how many words follow and which are references. Then come the words, eight
  little-endian bytes each. This is not the frame that the WebAssembly modules use.
- A turn that fails leaves no trace, and the actor restarts with the state of the turn before.
- Everything else is refused by name with `E_NOMINAL_ATTOASSEMBLY_UNSUPPORTED`: `double`,
  fields that change, `tear_down`, `await`, `durable` actors, `self.send`, and recursion, unless a function returns the call
  of itself outside `try` and `defer`. `main` is not compiled.
- The format allows 64 values at a time in one function, 16 functions, 15 places in an actor that start one or get one in a
  message, and 4,096 steps with all calls expanded. With strings or arrays it is 64 functions and 16,384 steps. At
  most 1,024 of them may send to actors, start or stop them. A tenant may have 64 actors, with 262,144 steps in all their
  turns and start steps together. A program that needs more is refused with `E_NOMINAL_ATTOASSEMBLY_LIMIT`.

## Waiting

A program can `await` its own functions, calls that it kept, function values, methods behind an interface,
`process.sleep_async`, and `fs.read_text` and `fs.write_text` of `std.fs`, wherever a value is computed. Since tasks and threads are refused, nothing else of the program could run meanwhile. So the host
finishes the operation before it returns to the module, and a function that waits is compiled like any other. A host with
other work can suspend the whole instance there instead, for example with JavaScript Promise Integration.

`wasm/src/host_waits.rs` describes the imports. Actors in a tenant VM wait in another way: their turn ends, see
`wasm/src/wait.rs`.

## What it does not do

- Tasks, channels, threads, `select`, HTTP, standard input, `process.unique_id` and printing to stderr are refused
  with `E_NOMINAL_WASM_UNSUPPORTED`, but only when `main` can reach them. So are most actors, except with
  `--tenant-vm`.
- A `double` is calculated, compared and kept like in the native compilers, but printing one or turning one
  into text is refused with `E_NOMINAL_WASM_UNSUPPORTED`.
- Objects and strings are not freed while the program runs. An array's old element storage is reused.
  A program that needs more than 256 MiB traps at once: `catch`, `finally` and `defer` do not run.
- The native runtime stops at 512 nested calls. Here the limit is the engine's own stack.
- Without `--tenant-vm`, the module exports only `main` and `memory`.

## Tests

`cargo test --manifest-path nominal/wasm/Cargo.toml` needs Node. The expected output in
`wasm/tests/programs/*.out` and `wasm/tests/waits/*.out` is that of the native LLVM compiler for the same source. The
programs in `waits`, `files` and `env` come from its tests, except `anywhere.atto`.
`wasm/tests/tenant.mjs` is a small tenant VM with its own MessagePack code. It sends every shortened frame,
and every frame with one changed byte.

`cargo test --manifest-path nominal/attoassembly/Cargo.toml` compares random actors with an evaluator of the language. With
`-- --ignored`, a checkout of atto-source.llvm in `ATTO_LLVM_SOURCE` and a C++17 compiler, it also runs `tests/cases.tsv` in the real
tenant VM, with both AttoAssembly backends.

### Local serial requests

Standalone Wasm also supports stateless serial request actors with one
nominal UnaryRequest protocol, an explicit ActorMail handler and no
initialization or retirement hooks. The actor turn runs synchronously in
the module. An ask returns its own receipt, which can be awaited later.
A successful staged reply commits when the turn returns. A missing reply
or an aborted turn yields an error. A stopped actor refuses new requests.

Use `target.ask(message)` or `target.request(message)` and
`mail.reply(value).unwrap()` or `mail.respond_with(value).unwrap()`.
The receiver cannot wait. The standalone implementation supports
awaiting completion after stop. Waiting on a live target without a runnable
producer traps. Stateful actors, worker selection, timers and concurrent
scheduling require additional lowering. This profile is separate from
the tenant VM ABI.
