# Allocation census runtime characterization

Run `cargo build --locked --bin attoc && node tests/allocation-census-capacity.mjs target/debug/attoc`.

This test compiles two synthetic sources with the ordinary compiler and independently matches their source/artifact hashes to the typed allocation census. The class fixture allocates two eight-byte objects per completed call. The harness checks newly initialized payloads and untouched next slots at every call, then requires exactly two subsequent exhaustion traps with unchanged memory and a successful fresh-instance call. The scalar fixture has no exported memory and repeatedly returns the expected scalar result.

This is a characterization of the **current fixed bump allocator**. It deliberately demonstrates that completed calls do not reclaim these class allocations. It is not an ownership or lifetime certificate, proof of zero allocation on other paths, a general memory-safety theorem, or a requirement that a future reclaiming allocator retain this behavior. A future allocator replacement must replace this characterization with its own independently checked reclamation and capacity contract.
