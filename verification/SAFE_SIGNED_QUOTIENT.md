# Safe signed i64 quotient proof

Specification: signed integer division truncates toward zero. A dynamic
numerator with constant divisor is admitted only for divisors other than
zero and minus one while typed arithmetic error lowering is unavailable.

Run from the repository root with Z3 installed:

```sh
z3 --version
z3 -smt2 verification/safe-signed-quotient.smt2
```

Require the exact solver status sequence (ignoring the printed witness values):
five `unsat`, then three `sat`. An `unknown`, timeout, missing result, or
different status fails the proof. The three satisfiable queries are intentional
negative controls, not proof failures.

The obligations quantify over 64-bit bit patterns by searching for
counterexamples: sufficient and complete admission for unknown numerators,
literal minus-one safety when the numerator is proven not to be INT64_MIN,
and exact quotient values for divisors one and INT64_MIN. The negative controls
exhibit INT64_MIN/-1 and division by zero when guard clauses are removed.

The model takes the signed-division fault predicate from WebAssembly semantics:
zero divisor, or INT64_MIN divided by -1. This proves the abstract guard under
that predicate, plus two bit-vector quotient identities; it is not a proof
of parser, typechecker, emitter refinement, evaluation order, ordinary error
identity, or whole-program correctness. Actual compiler guest fixtures and
negative no-artifact tests remain required. Full source CI is not waived.
