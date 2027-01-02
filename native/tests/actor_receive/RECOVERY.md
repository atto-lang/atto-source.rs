# Opt-in serial actor commit recovery

Run `cargo test --locked --lib --test actor_recovery` in `native`.
The integration test compiles four closed guests with `oresc --actor-recovery-v1`,
removes the source, links each object with the serial FrameDispatcher test
host and checks the full event trace. One changes mail order and handles
a successful write after suspension. Another overflows during a resumed
step. Two consecutive timer waits exercise distinct continuation addresses.
The rejection cases include unsupported helper bodies, bad state and mail
bindings, malformed operators, missing effects and a 65th queued message.

This flag has its own opt-in host contract. The ordinary actor application,
checkpoint component, effects checker and default supervisor admission
retain their existing restrictions. Only trusted objects produced by the
matching compiler profile are supported. A host must own all calls, the
frame, mailbox, continuation, wait tokens, timer and output sink. The
qualification host uses virtual milliseconds, a bounded FIFO, a fresh
dispatcher incarnation after error and an in-memory transcript. It never
sleeps, and it makes no claims about wall time, crash durability, TenantVM
isolation or general actor language coverage.

## Accepted subset

See [the example](../fixtures/recover-serial.atto). One serial actor owns
one nonnegative integer initialized from a literal. Its suspending receive
declares read and write effects, binds a scalar integer mail value, and
supports equality guards with terminal return or throw. A guard can make
checked integer additions in critical write scopes. A right-hand operand
is a nonnegative literal or a local obtained by awaiting a checked local
identity function on a literal. Even though the value is statically known,
its await still yields a commit. Timer waits accept 1 through 86,400,000 ms.
At top level the handler can print the current scalar state. Error names
are one ASCII word of up to eight bytes. The closed entry spawns one
actor and queues 1 through 64 nonnegative integer literals in source order.

## Calling the component

The object exports two C ABI functions. All values are signed 64-bit words.

- `atto_recovery_input_v1(index)` returns the initial value at index 0,
  subsequent mail at indices 1 through N and -1 for any other index.
- `atto_recovery_step_v1(pc, mail, state, out)` accepts the entry PC 0
  or the matching continuation returned for the same live invocation.
  The caller supplies a writable buffer of three words. Their meanings are
  listed below. An untouched word remains caller-owned.

| Result | Output words | Host action |
| --- | --- | --- |
| 0 | State, 0, 0 | Commit, retire and take the next mail |
| 1 | State, continuation, delay in ms | Commit and park. Zero delay still requires a fresh wake |
| 2 | Printed integer, continuation, 0 | Capture output and continue within the same turn |
| -1 | Untouched | Reject invalid continuation or wrong guard mail |
| -2 | Untouched | Abort the step on arithmetic overflow |
| -3 | Untouched, untouched, zero-padded little-endian ASCII error | Abort the step on explicit failure |

The host discards failed writes, fences the old incarnation, and carries
the last commit and remaining queued mail into the new incarnation.
Raw PC values do not confer wake authority. The test checks premature
dispatch, admission during suspension, duplicate wake, ticket replay
and stale callback rejection through the dispatcher.

## Reproduce the external Ledger case

Set `LEDGER` to the unchanged
[conformance guest](https://github.com/atto-lang/atto-platform-conformance/blob/c09c077b8451914ed57fabce6660c7a68bc705d8/fixtures/actor-commit-recovery-v1/ledger.atto).
From `native`, run

```sh
cargo build --locked --bin oresc
target/debug/oresc --actor-recovery-v1 "$LEDGER" target/recovery.o
rustc --edition=2021 -Dwarnings tests/actor_receive/recovery.rs \
  -C link-arg=target/recovery.o -o target/ledger
target/ledger 'mail 1 await 0 commit 10 restart ready mail 2 print 10 await 1 commit 30 restart timer mail 3 print 30 return 30 final 30 incarnation 3 time 1'
```
