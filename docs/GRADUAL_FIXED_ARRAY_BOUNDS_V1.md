# Gradual verification of fixed-array bounds

The opt-in bounds pilot checks one named callable in a closed file using the existing integer refinement profile. The [copy_prefix fixture](../tests/fixtures/gradual-bounds/copy-prefix.atto) copies zero, one, or two elements into a lexical fixed array and returns the sum of the destination. The compiler represents these immutable arrays as distinct scalar cells.

```sh
attoc tests/fixtures/gradual-bounds/copy-prefix.atto -o checked.wasm
attoc --verify-bounds-v1 report tests/fixtures/gradual-bounds/copy-prefix.atto copy_prefix
attoc --verify-bounds-v1 require tests/fixtures/gradual-bounds/copy-prefix.atto copy_prefix -o required.wasm
```

The report gives each selected array read's source location, receiver name, inferred index interval, receiver length, and result. The required build admits the same checked guest only when every selected obligation is proved. Both builds retain each runtime index guard. In the fixture, counts outside `0..=2` return the checked boundary's status code `99`. Changing `count - 1` to `count` demonstrates an actual runtime trap and an artifact-free required-build rejection. A different callable's unresolved access remains available to an ordinary checked build.

This profile covers lexical immutable `Array.of` values with local or literal integer indices. General slices, external array parameters, and proof-based check elision are outside the pilot.

The [counted fixture](../tests/fixtures/gradual-bounds/copy-prefix-counted.atto) uses a declared counter refinement and the parameter's range to prove the two source reads. The compiler checks that the counter refinement holds on entry and after each iteration. The copied elements occupy scalar destination cells in Wasm.
