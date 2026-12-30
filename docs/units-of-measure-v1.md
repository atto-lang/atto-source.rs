# Verified quantities and refinement flow

The Rust browser compiler checks unit dimensions and exact scales before erasing units into scalar Wasm. A standalone quantity program can use file-local declarations, typed bindings and private helpers. The measurement prelude supplies standard units to an eligible public scalar main. Imported unit identities, affine conversions and a cross-language quantity ABI remain outside this profile.

```atto
define dimension Time;
define unit Second: Time;
define unit Millis: Time = Second / 1000;
pub fnc main() -> int {
    return 84000<Millis>.to_unit<Second>() / 2<Second>;
}
```

Conversions must be integral and representable. The source frontend uses bounded 256-bit scale components. The separate Rust units API uses reduced 128-bit rational scales with nine dimensions. Neither API implicitly adds values with different scales.

## Control flow and contracts

```atto
type Positive = int where self > 0;
fnc positive_or_one(int x) -> Positive ensures result > 0 {
    if 0 < x { return x; }
    return 1;
}
pub fnc main() -> int { return positive_or_one(42); }
```

In files with scalar refinement aliases or a recognized scalar contract header, ordinary compilation checks each callable containing an if or while using the strict control-flow verifier. Each return must establish its declared range and postconditions. A mutable assignment replaces earlier facts. A break merges its own facts with the false condition at loop exit. Calling a helper requires proving its preconditions.

Straight-line ordinary arithmetic can still trap at runtime. Strict verification additionally requires static arithmetic proofs in every callable. An unproved obligation in a verified body is a compilation error. The compiler never retries it in a less restrictive mode.

The verifier is conservative. It can prove interval bounds, selected exclusions and direct parameter relationships. It may reject valid postconditions requiring symbolic reasoning across different mutable slots.

The Rust API creates reduced positive scales with `Ratio::new` and bounded exponent vectors with `Dimension::new`. Read their components with `numerator()`, `denominator()` and `powers()`. A scale has no derived ordering because comparing its stored components lexicographically would misorder fractions.
