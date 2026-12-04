# Experimental mobile counter call ABI v1
Opt-in CLI: `attoc --mobile-counter-wasm-v1 source.atto -o new.wasm`.
Closed two-function, synchronous integer profile only. The first declaration
must explicitly be public counter_step(int,int): int. main remains zero-arg.
The normal checked compiler and actual typed IR select the function, not a
text rewrite or synthetic Wasm body. Admission rejects effects, memory,
imports, loops, recursion, optional/mutable parameters, extra functions,
specialized lowerings and unadmitted expressions. The extra export
atto_mobile_counter_step_v1 has type (i64,i64)->i64. Ordinary emission
unchanged. Trusted artifact and fresh instance per invocation required;
this does not establish a general export ABI, untrusted sandbox, or actor
owned state. Runtime input/result checks belong at the host boundary.
