# Generated scalar header pilot (candidate, NOT_EXECUTED)

Run `cargo run --locked --example atto_header_scalar_v1 < input.atto` or `cargo test --locked --example atto_header_scalar_v1`. For example:

```atto
export pub fnc add;
fnc add(int x): int { return x + 1; }
pub fnc main(): int { return add(41); }
```

Outputs a deterministic diagnostic signature report for explicit public scalar exports, checked against the ordinary frontend and compiler. It deliberately excludes implicit visibility, package exports, nominal types, named arguments, default values, effects and proof metadata. It is not an importable .attoh/.attoi contract, never sufficient for separate compilation or cache admission. Compiler-generated effects are not represented. Ordinary source compilation remains unchanged. The initial implementation still performs ordinary codegen; early interface publication, typed provenance, dependency graphs and multicore scheduling remain open. No test was executed on the exact PR head at creation. See atto-spec #600 and existing incremental compilation proposal.
