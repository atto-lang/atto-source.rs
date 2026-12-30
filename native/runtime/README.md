# Closed one-message actor applications

On Linux, from native, run the following commands.

```sh
cargo build --locked --bin oresc
target/debug/oresc tests/fixtures/ordinary-lifecycle.atto guest.o
rustc --edition 2021 --crate-type staticlib runtime/one_message.rs -o libone.a
cc guest.o libone.a -ldl -lpthread -lm -o guest
ATTO_TRACE_ONE=1 ./guest
bash tests/actor_receive/application.sh
```

The default object path and --check accept one ordinary or serial actor type
with a synchronous ActorMail<int> receive and a single caller. The closed
caller must await readiness, send one nonnegative decimal i64, consume
one output per child, write the final value and await completion. The receive may return its
payload unchanged or add or subtract a nonnegative decimal i64 before
ending. The compiler rejects overflow for the known input.

The example host binds one supervisor named workers. The profile accepts
exactly one explicit selection via `under workers` or
`with { supervisor = workers; }`. Both lower to the same named host symbol.
Bare spawn is rejected. This is a fixed, synchronous child scope without
concurrent supervisor shutdown, distributed authority or dynamic registration.

Up to eight distinct siblings may forward the previous scalar output in spawn order.

The generated main supplies the mode and payload to a linked Rust runtime.
The runtime constructs an immediately ready FrameDispatcher, admits one
owned frame, calls the generated receive, fences admission, consumes the
output and retires the frame before checking quiescence. Trace events go
to stderr. The linked object and host must be trusted together.

This profile tests synchronous completion with one message per actor. It
cannot establish concurrent scheduling, general async lowering, tenant
isolation, durable execution, or hard real-time guarantees. Scalar analysis
exports and alternate build profiles remain outside its scope.

### Worker budget

The host may set ATTO_WORKERS_MAX_CHILDREN to a single digit from 1 through 8.
The default is 8. Invalid settings return E_SPAWN_POLICY. Each child reserves
4608 logical heap bytes, 1024 stack bytes, eight mailbox bytes and one message.
These units follow the scalar .NET profile and do not bound process memory.
The closed group reserves before readiness. Excess demand rolls back earlier
reservations and exits with E_SPAWN_QUOTA before any receive or output.
The gate is local to this synchronous root invocation.
