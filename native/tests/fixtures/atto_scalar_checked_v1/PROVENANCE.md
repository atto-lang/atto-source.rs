# Canonical Java checked-overflow fixture forward-port

Source: ores-truffle-oreslang/oreslang-source.java @ c39100b400c4dc1475dd25f5946b136b7032d5f6; registry contracts/atto-scalar-v1/cases.json (historical evidence status NOT_EXECUTED). Exact copies recovered from atto-lang/atto-source.rs #452, whose older root MIR is not the active native crate.

- checked-add-overflow.atto: eed3113842125b1d2a295a11e3cc01a5c1e3da00
- checked-sub-overflow.atto: 3f80e2eff35147984b040eb0a0215b439d20d09b
- checked-mul-overflow.atto: e608942c7e84fddb6ad7ca119a4a11d88aa9434b
- eager-unused-overflow.atto: ff0c520f2bc2efcc3daf032eb61fddc8f0c91d48

The native Rust static-admission and compatibility APIs must report checked_overflow; the checked runtime emitter must still emit an object. The ordinary wrapping API is unchanged. Source identity is not compiler execution or cross-backend runtime parity. The dedicated native preflight workflow verifies fixture bytes before running production compiler tests.
