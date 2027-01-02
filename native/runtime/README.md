# Closed one-message actor applications

From `native` on Linux x86-64, Linux arm64 or macOS, run the following commands.

```sh
cargo build --locked --bin oresc
target/debug/oresc tests/fixtures/ordinary-lifecycle.atto guest.o
rustc --edition 2021 --crate-type staticlib runtime/one_message.rs -o libone.a
cc guest.o libone.a -ldl -lpthread -lm -o guest
rustc --edition 2021 -D warnings tests/actor_receive/observe.rs -o observe
./observe ./guest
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
output and retires the frame before checking quiescence. The linked object
and host must be trusted together.

## Output and backpressure

The raw application requires a connected, nonblocking stream socket on
descriptor 1. Budget diagnostics and optional tracing with `ATTO_TRACE_ONE`
use a separate socket on descriptor 2. The trusted launcher owns the descriptors and must keep
them open and nonblocking, including every alias, throughout the call.
The guest checks the flags and uses `send` with `MSG_DONTWAIT` and
`MSG_NOSIGNAL`. It never changes the flags. A terminal, regular file,
pipe or blocking socket is unsupported for direct guest output.

This closed profile cannot resume a pending output. On backpressure,
disconnect or an unsupported destination, it returns status 1 after
retiring the child frames. A partial prefix can already be visible. Do
not replay a failed call as though it produced nothing. Trace events
are best effort. The first failed trace send disables further tracing
without affecting the actor result.

`observe` is a test host. It gives the child two socket endpoints and
reads neither endpoint until the child exits. It then prints the captured
transcript for the existing shell assertions. The conformance adapter
`runtime/run.sh` uses this same observer. The pressure tests separately
fill each socket, restore blocking flags on deliberately invalid inputs
and close each peer. They check the guest status and both siblings'
terminal records when output fails. The observer's three-second watchdog
detects hangs.

## Repeating the launch measurement

Use the two-sibling fixture and the library built above.

```sh
target/debug/oresc tests/fixtures/siblings-lifecycle.atto siblings.o
cc siblings.o libone.a -ldl -lpthread -lm -o siblings
rustc --edition 2021 -O -D warnings tests/actor_receive/observe.rs -o observe
./observe ./siblings --bench
```

The observer rotates through writable sockets, saturated output and
saturated tracing. Each case gets ten warmups and 200 measured launches.
Every trial checks the result, status and available lifecycle events.
The median, p95 and maximum cover process spawn through observed exit in
microseconds, including process startup and observer polling. Socket
setup and transcript collection are excluded. Compare conditions within
one run. These timings cannot establish actor throughput or scheduler
latency.

This profile tests synchronous completion with one message per actor. It
cannot establish concurrent scheduling, general async lowering, tenant
isolation, durable execution, or hard real-time guarantees. Scalar analysis
exports and alternate build profiles remain outside its scope.

## Worker budget

The host may set ATTO_WORKERS_MAX_CHILDREN to a single digit from 1 through 8.
The default is 8. Invalid settings report E_SPAWN_POLICY. Each child reserves
4608 logical heap bytes, 1024 stack bytes, eight mailbox bytes and one message.
These units follow the scalar .NET profile and do not bound process memory.
The closed group reserves before readiness. Excess demand rolls back earlier
reservations and reports E_SPAWN_QUOTA before any receive or output.
Both failures exit with status 1 even when the diagnostic socket is
unavailable or full. The diagnostic text is best effort.
The gate is local to this synchronous root invocation.
