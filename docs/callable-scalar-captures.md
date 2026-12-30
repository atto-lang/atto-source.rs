# Scalar capture timing

The Rust compiler's local callable lowering evaluates bound expressions from
left to right when the binding runs. A dollar placeholder consumes no value.
A curry stage evaluates its new operand when that stage is applied. Remaining
call arguments run at invocation.

```atto
const f = sub::partial $, record_value(4);
const twice = f::and_then f;
return twice(50);
```

If record_value prints and returns its argument, this prints 4 once and
returns 42. Both stages read the same saved value. A query such as
`f::arity!` also preserves the earlier binding's effects, even when no
invocation follows.

Literals can remain inline. The compiler emits typed locals for supported
expressions built from supported scalar literals, integer addition,
subtraction, multiplication, negation and statically resolved ordinary calls.
The ordinary checker still checks call inputs and binding types. The generated
program uses direct calls and needs no runtime code generation. The callable plan stays within its defining function.

## Lexical copies

A plan may read integer, Boolean and floating-point values from immutable
parameters and preceding scalar `val` or `const` declarations. The compiler
retains their initializers in source order and copies each computed operand
at its binding point. For example, the same compiled body can handle
different inputs on each invocation.

```atto
fnc subtract_offset(int value, int offset): int {
    const shifted = sub::partial $, offset;
    return shifted(value);
}
```

The lexical environment is a compile-time name and type table. Fresh
receivers stay separate from scalar copies. Locals must precede the
callable bindings. Mutable bindings, later names, borrowed values, object
transfers and returning the plan are outside this profile.

## Explicit scalar ownership

A complete operand of a partial binding, curry stage or final local plan
call can use `copy! name` or `take! name` for a scalar in the lexical table.
The compiler retains the ownership operation in the initializer of a fresh
local. The normal move checker sees the source access at binding time, even
when the plan is unused or only queried for arity.

```atto
val amount = 4;
const f = sub::partial $, take! amount;
const twice = f::and_then f;
return twice(50);
```

This returns 42. Reading amount again after the partial binding is a
use-after-move error. Substituting `copy! amount` leaves the source readable.
Reusing f reads the saved scalar, so no second transfer occurs. This does
not establish reusability for a resource-owning or borrowing closure.
Nested transfers inside a computed capture remain unsupported.

## Conformance

Run `node tests/sequence_callable_execution.mjs` with ATTOC and
ATTO_COMPILER_WASM set to the native and wasm32 compiler paths.
The shared cases in `tests/contracts/callable-scalar-captures-v1.json`
`tests/contracts/callable-lexical-captures-v1.json`
and `tests/contracts/callable-ownership-captures-v1.json`
contain complete programs. Compare both return values and output for
accepted programs. Rejections require the named diagnostic and no guest.

## Extending capture support

Before admitting owned objects and borrowed captures, record the type, capture mode and lifetime
of each value and bound receiver. Check moves at binding time for `take!`,
copy eligibility for `copy!`, and sharing permissions for `share!`.
For `borrow!`, prove the loan covers every invocation and cannot outlive its
owner. Check escapes and suspension at each curry stage. Track whether the
result can be invoked more than once, and drop initialized captures once on
success or failure. Isolated actors must receive independent data, with no
shared backing. These checks are prerequisites for extending this pass.
