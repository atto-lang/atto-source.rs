# Frozen-weight scalar inference v1

Shared numerical target: atto-lang/atto-ml-conformance#2. The network is two scalar dense outputs of a 2-input/2-hidden/2-output ReLU network, with compile-time immutable coefficients and bounded signed-int8 inputs. The runner compares four independently expanded affine regions against the layered reference for all 65,536 input pairs; it compiles 121 representative pairs and runs actual generated guest code. A wrong oracle must fail, and a write to a const coefficient must be rejected with no artifact.

This is a **scalar inference qualification target**, not model loading, floating-point equivalence, tensor ownership, CNN or training support. Bounded integer arithmetic never exceeds the signed 64-bit domain. LLVM checks -O0/-O2; Rust compiles actual Wasm and instantiates it without host imports. No backend is admitted until an exact-head stepful run passes.
