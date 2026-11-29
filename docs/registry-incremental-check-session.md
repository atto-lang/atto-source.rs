# Registry isolated check session (current main)

This recovers a conservative part of historical #590 without replacing newer
registry namespace, package identity or ownership code. The explicit host
session memoizes only successful isolated checks of closed direct-function
units, using verified complete package lock identity and namespace with a
target fence. The memo retains at most one successful generation (at most 64
linked namespaces). Current registry admission, export visibility, closed-call
restrictions and the complete joined compiler still run. No raw caller
proofs, durable cache or checked AST serialization. Borrow-evidence mode
bypasses the memo without replacing it. Failed builds do not commit state.

A changed package lock invalidates all namespaces of that package; a root-only
edit retains isolated checks. Finer authenticated namespace fingerprints and
actual retained typed IR remain future work. Counts are isolated check calls,
not whole-program checker passes or a performance benchmark.
