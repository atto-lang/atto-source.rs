# AttoLang lambda return-type syntax (parser profile v1)

The preferred braceless form is `|parameters| : ReturnType -> body`.
The annotation is optional: return types should normally be inferred from
expressions and contextual callable signatures (when the relevant backend
supports closure typing). Do **not** write `=>` in new formatted code.

```atto
val values = rx.Observable.from_iter([1, 2, 3, 4, 5]);
val small_doubled = values
    .filter(|n| : bool -> return n < 4;)
    .map(|n| : int -> return n * 2;)
    .take(2);
```

Accepted forms (syntax):

- Inferred statement: `|n| -> return n * 2;`
- Explicit statement: `|n| : int -> return n * 2;`
- Inferred expression: `|n| -> n * 2`
- Explicit expression: `|n| : int -> n * 2`
- Braced: `|n| -> int { return n * 2; }`
- Legacy typed braceless: `|n| => int -> return n * 2;` (accepted for compatibility, not preferred)

The semicolon is part of a braceless `return` statement. It is required
inside a call argument before the closing `)`. For a same-line standalone
binding such as `val cb = (|n| -> return n;);`, the inner `return;` and
outer `val;` have distinct statement terminators. Expression bodies do not need
an inner semicolon. Multiple statements require `{ ... }`.

## Grammar and disambiguation

```ebnf
lambda             = "|", [parameters], "|", [":", type], "->", lambda_body
                   | "|", [parameters], "|", "=>", type, "->", lambda_body ;
parameters         = identifier, {",", identifier} ;
lambda_body        = expression | "return", expression, ";" | block ;
block              = "{", {statement}, "}" ;
```

The `:` annotation belongs to the parameter-pipe pair. The following `->`
marks the body boundary. `|` remains boolean OR in conditional-expression
contexts; a `|` in primary-expression position opens a lambda parameter list.
Qualified and nested generic return-type syntax is preserved, including
keyword-like module path segments such as `my.types.Response`. Speculative
recognition of the legacy braced form restores parser state and propagates
nesting/security-limit errors instead of silently retrying an expression.
Names and type
resolution are separate from parsing. Repeated parameter names fail closed.

## Implementation status

`atto-source.rs` recognizes these lambda expressions as AST nodes, including
those nested inside method-call arguments. This is **syntax-only**: the Rust
browser compiler does not yet implement callable value types, capture/borrow
checking, callback invocation, Rx Observable methods or Wasm closure lowering.
It reports `E_UNSUPPORTED` rather than emitting an invalid Wasm artifact.
The formatter project must still implement canonical rendering and round trips.

## Contextual noncapturing type checking (signature-only)

The Rust frontend now exposes `check::lambda_types::check_noncapturing`.
Given an expected callback parameter list (e.g. `[int]`), it can infer a
scalar result type from the lambda body or validate an explicit annotation.
It checks basic arithmetic, comparisons, local `val`/`let` bindings,
immutable reassignment, and return paths through `if`/`else` blocks.
It refuses unknown/outer variables, `self` captures, unsupported effects,
nested closures and non-scalar type annotations rather than guessing.

This is **not** a callable-value type in the executable compiler IR; no
closure objects, Rx method integration, ownership transport, callback
invocation or Wasm closure lowering are implemented. The normal `compile()`
path continues to reject lambda values with `E_UNSUPPORTED` until those
capabilities have been tested independently.

## Audit hardening: unreachable tails and nested statements

The signature-only lambda analyzer now rejects any statement after a
provably terminating return or an `if` whose every arm returns, using
`E_UNREACHABLE`. It does not silently ignore captures, mismatched returns,
or unimplemented effects in such tails. A bounded statement-depth budget
applies independently of expression-depth limits, including ASTs constructed
directly by tooling rather than via the parser. The `self` binding is also
prohibited at the type-checker boundary. These are intentionally conservative
checks: they do not grant executable closures or a Wasm callable ABI.

## Direct-call execution milestone (limited browser Wasm profile)

A single local immutable lambda per ordinary function can now be invoked
directly in the same function, provided its first call uses scalar literal
arguments. The compiler infers argument types from that call, verifies the
lambda with the noncapturing type checker, and emits a private typed Wasm
function using the existing direct-call ABI.

Example: `val double = |n| : int -> n * 2; return double(21);`
executes with result `42`. An explicitly terminated lambda return must
be parenthesized, as in `val double = (|n| -> return n * 2;);`.

A lambda that is only called is a compile-time declaration, not a runtime
handle. It uses ordinary typed Wasm direct calls. Positive/negative guest
fixtures and native-vs-Wasm byte parity protect this subset. A lambda that is
used as a value is described in the next section.

## Function values

A named function or a lambda can be a local, a parameter or a result:

```atto
fnc inc(int x): int { return x + 1; }
fnc apply(fnc(int) => int f, int x): int { return f(x); }
pub fnc main(): int { return apply(inc, 1) + apply(|x| -> x * 2, 20); }
```

Every spelling of a function type in the spec is accepted and names the same
type: `fnc(A) => R`, `(A) => R`, `(A) -> R`, `(A). => R`, `|A|. => R` and
`Fnc<R, (A)>`. `function_type_spelling` turns them into one token form.

`check::function_values` gives each function type a private enum with one variant
for each function that the program uses as a value. A call through a value
calls a generated function that matches on the variant and then calls the target
directly. There is no function table and no allocation, and a program cannot
make a value that names anything else. Coverage and index output show the
generated function as `$call_N` and a lambda as `$fn_N`.

Limits:

- Parameters are `int`, `bool`, `float` or `string`; a result may also be `void`.
- A lambda that is used as a value cannot use the locals around it (`E_CAPTURE`).
  Its parameter types must be written or given by the place where it is used.
- A function value cannot be a field, a message or a type argument.
- The function cannot suspend, be a generator or have a `mut` or `rebind` parameter.
- A lambda that calls a function or a method needs a result type when nothing else
  gives it one: `val f = |int x|: int -> inc(x)`.
- An imported function can only be called. Pass it as `|int x| -> inc(x)`. Inside an
  imported file, its own functions have the same limit.
- The result of a call cannot be called directly: write `val g = f(1); g(2)`.

## Direct-call scope audit

Direct-call desugaring now preserves the same-scope local-name history before
removing the callable declaration, preventing duplicate bindings from being
laundered through a compiler-private generated function. An existing lexical
binding in an earlier *nested* block remains independent. Shadowing the
callable after declaration remains unsupported. Forged direct ASTs cannot
claim generated private function names, and recursive AST rewrite walks have
independent expression and statement nesting limits. These protections apply
to the direct-call-only subset.

## Typed callable-signature IR (pre-indirect dispatch)

The Rust checker now exposes a bounded scalar `CallableSignature` and a
validated `TypedCallable` descriptor in `check::callable_ir`. The existing
direct-lambda desugaring now constructs that descriptor for a private
function index and checks its invocation signature before handing the
desugared function to the normal checker and Wasm backend. Argument arity,
parameter types, supported scalar profiles and module-function bounds are
validated centrally. This does not add observable changes to guest Wasm
function indexing or the existing direct-call contract.

The `CallableTarget::Indirect` variant is a **reserved IR intent**, not an
implemented feature: construction fails with `E_UNSUPPORTED` until a
per-instance Wasm table ABI, stale handle checks, ownership and type-index
validation are implemented. Function values do not need it. Closure captures in
function values and Rx callbacks are still unsupported.

## Source callable types

The browser frontend now recognizes scalar callable type syntax such as
`fnc(int) -> int`, `fnc(int, bool) -> string`, and `fnc() -> void`.
For example, a declaration may use `fnc(int) -> int callback` as a
parameter type, or `val callback: fnc(int) -> int = ...` as an
annotated binding. Identical scalar signatures are interned by canonical
shape (including aliases such as `boolean` / `bool` and
`String` / `string`), not by source position.

The parse/check boundary enforces parameter count and scalar-only types,
resolves canonical signatures into `CallableSignature`, and rejects
forged or malformed signature metadata.

The earlier direct-lambda profile (private, noncapturing direct Wasm calls)
continues to work unchanged.

When a lambda is explicitly annotated with a callable type, the
compiler performs contextual arity, return-type, and capture analysis.
For example, an annotated `fnc(int)->bool` lambda returning an integer produces
`E_TYPE`, while referring to an outer variable produces `E_CAPTURE`.

### Bounded factory-result scalar replacement (current-main forward-port of #146)

A standalone two-function program may return a pure expression-bodied `fnc(int)->int` from a factory with one to sixteen immutable int parameters, and bind one to eight unannotated val results in main. The factory arguments are closed scalar expressions; the terminal result uses only direct callback invocation and scalar arithmetic. The compiler validates the complete restricted source shape, including reserved identities, duplicate parameters, exact callable metadata, effects and capture names; it then type-checks the complete lifted callback and every argument with the production checker. It never introduces a callable object, guest memory or indirect dispatch. Unsupported forms follow the unchanged compiler path and are not made executable by this optimization. The historical #146 heap-backed wider profile and #134's separate owned-environment work are NOT integrated by this forward-port. Semantics are scoped to a fresh guest invocation, not host-visible memory exports or repeated invocation exhaustion of the historical heap implementation. No physical stack, general returned-callable ABI or actor transport claim.
