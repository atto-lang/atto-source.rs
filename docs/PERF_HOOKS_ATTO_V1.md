# Backend-owned AttoLang perf hooks v1 — rs
 
**Status: source candidate and static admission tests ONLY; guest execution, JIT emission and strict AOT not verified.**

This repository maintains its own `.atto` core/stdlib/alloc implementation. It does **not** import shared runtime library source from `atto-common-source` and it may use different backend-specific code, while keeping stable numeric probe IDs and equivalent event semantics.

## Implemented source candidates

- `stdlib/perf.atto`
- `stdlib/perf_ids.atto`
- `stdlib/alloc/perf_trace_buffer.atto`

Canonical probe identity: 23 actor.user_mail.queue; 24 actor.user_mail.dispatch;
25 scheduler.turn.queue; 26 future.waiter.notify; 27 map.set;
28 map.get_optional; 29 map.delete. These are static and never derived
from the order of declarations or runtime names. Registry and offline
generation contract: `atto-lang/atto-common-source#136`.

## Backend-specific requirements

Rust compiler: typed AST/MIR insertion must preserve owner lifetimes and emit direct precompiled hook calls. This library candidate does not prove that the Rust frontend supports these stdlib imports or their guest execution.

## Instrumentation and safety

A future typed compiler pass must choose fixed sites and generate a complete
AOT probe plan. Compile-time OFF removes clock calls and recording entirely.
Runtime disabled or unsampled paths must branch before clock access and
allocation. Enabled events are numeric only; secrets, payload data, actor
state and unbounded labels must not enter the hot path. The software
buffer candidate is owner-local and drops at its fixed capacity (up to
65536 entries) without waiting, expanding or exporting. Producer-side
network, filesystem, stdout, logging and blocking are prohibited.

AOT must always work with JIT absent. Optional JIT may optimize previously
assigned sites but may not expand macros at runtime, mint capabilities, or
alter output semantics. Scope exits include normal returns, throw/raise,
panic, cancellation, await/resume and actor lifecycle boundaries; the
compiler must prove each executes or suppresses hooks correctly and exactly
once per defined event, not merely rely on manually paired user calls.

## Current validation

```sh
node --test tests/perf_source_contract.test.mjs
```

That command checks static source invariants only. It is **not** proof
of parser/import acceptance, host or guest execution, native AOT, browser
Wasm module execution, runtime JIT, or performance characteristics.
Missing/zero-step CI jobs are `NOT_EXECUTED`. A complete backend parity
receipt requires exact head SHA, complete source tree, successful material
runner steps, positive/negative compiled guest fixtures, disabled-path
allocation/clock evidence, overflow/ownership tests and a linked program-
specific strict AOT artifact (or closed Wasm module). Use the shared
versioned contract but keep library source independently maintained.

## Reconciliation with current main

Preserves all current compiler modules and adds only the perf registry module declaration. The stale source test expecting modulo now checks the actual guarded quotient/product form; negative guest compilation must execute and exit normally (a timeout or missing compiler is not rejection evidence). The alloc-tier candidate may allocate on enabled recording; it is not the preallocated/no-allocation hot path and must not be used as hard realtime or zero-GC instrumentation evidence. The fixed Rust counter bank is a host reference only. Pure policy guest fixtures extract function bodies; import/link qualification still requires actual module resolution and the full clock/buffer implementation. No guest execution or Rust test pass is asserted by this reconciliation.

## Executed compiler failure and proof boundary (2026-11-30)

Run 46336511347 executed the static lane successfully, 4/4 Rust counter-bank tests and a real attoc build; guest compilation failed on the first variable divisor with E_UNSUPPORTED. The checker currently recognizes literal nonzero divisors only (and guards MIN/-1). No arithmetic checks were removed. Under the original policy guard, 0 <= x <= i64::MAX and 1 <= d <= 65536; hence q=floor(x/d) is nonnegative, 0 <= q*d <= x, and neither signed division nor multiplication can overflow. q*d == x iff x mod d == 0. An independently executed BigInt boundary model covered 458,783 pairs (458,752 admitted and 31 rejected); no counterexample. This is a mathematical argument for the policy, not an authenticated compiler proof or a full i64 exhaustive run. Existing report-only proof candidate #937 and arithmetic candidates #739/#686 are related; #739 does not admit live dynamic division. Keep the checked compiler boundary until a verified refinement can be integrated.

The required guest harness now runs each exact original policy function separately, keeps the combined-program check, and isolates the ambient-clock negative so an unrelated division error cannot mask it. Failed subtests fail the parent job; there is no skip or fallback for required mode. The new harness has not executed on attoc yet.

## Bounded portable sampling candidate

Follow-up to executed isolated guest run 46534988017: six policy guests and isolated clock negative passed; four sampling guests and combined guest failed on variable division. To unblock the pure policy reference without weakening checker admission, use binary subtraction of doubled divisor multiples, with literal /2 only. Guard ensures d>=1 and x>=0; doubling only if step<=floor(x/2), so no overflow; descending steps remain multiples of d until the final division, subtract only when remaining>=step. Greedy binary reduction leaves remainder in [0,d), preserving divisibility. At most 125 total loop iterations for signed i64; fast paths cover zero and unit divisor. Independent BigInt model: 478,783 comparisons, zero disagreements, observed maximum 123 loop iterations. This is not a measured latency bound or a compiled guest pass. The Rust counter bank and stdlib optimized sampling source remain unchanged; do not use the slower portable policy as the hot-path default without benchmarking. The compiler proof PR #937 remains the path to verified efficient dynamic division. New guest cases and combined gate are mandatory, pending CI.
