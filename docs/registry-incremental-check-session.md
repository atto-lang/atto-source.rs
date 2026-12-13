# Registry isolated check session (current main)

This recovers a conservative part of historical #590 without replacing newer
registry namespace, package identity or ownership code. The explicit host
session memoizes only successful isolated checks of closed direct-function
units, using verified manifest and complete namespace source inventory with a
target fence. The memo retains at most one successful generation (at most 64
linked namespaces). Current registry admission, export visibility, closed-call
restrictions and the complete joined compiler still run. No raw caller
proofs, durable cache or checked AST serialization. Borrow-evidence mode
bypasses the memo without replacing it. Failed builds do not commit state.

A source-only repin invalidates the affected namespace, not unrelated closed units. All logical paths and exact file bytes in the namespace are included; the entire manifest remains a conservative identity fence. Every current lock is verified and export resolution still uses its current package identity. Actual retained typed IR remains future work. Counts are isolated check calls,
not whole-program checker passes or a performance benchmark.
