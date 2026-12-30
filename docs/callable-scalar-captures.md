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

Literals can remain inline. The compiler emits typed locals for closed
expressions built from supported scalar literals, integer addition,
subtraction, multiplication, negation and statically resolved ordinary calls.
The ordinary checker still checks call inputs and binding types. The generated
program uses direct calls and needs no runtime code generation. This pass
does not accept arbitrary lexical reads or escaping capture environments.

## Conformance

Run `node tests/sequence_callable_execution.mjs` with ATTOC and
ATTO_COMPILER_WASM set to the native and wasm32 compiler paths.
The shared cases in `tests/contracts/callable-scalar-captures-v1.json`
contain complete programs. Compare both return values and output for
accepted programs. Rejections require the named diagnostic and no guest.

## Extending capture support

Before admitting lexical captures, record the type, capture mode and lifetime
of each value and bound receiver. Check moves at binding time for `take!`,
copy eligibility for `copy!`, and sharing permissions for `share!`.
For `borrow!`, prove the loan covers every invocation and cannot outlive its
owner. Check escapes and suspension at each curry stage. Track whether the
result can be invoked more than once, and drop initialized captures once on
success or failure. Isolated actors must receive independent data, with no
shared backing. These checks are prerequisites for extending this pass.
