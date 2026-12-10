# CBC composed checked withdrawals (draft)
Linked: https://github.com/atto-lang/atto-spec/pull/631 and https://github.com/atto-lang/atto-platform-conformance/pull/1826.

For signed i64 nonnegative b,a,c, admit two withdrawals when a <= b and c <= b-a. This is equivalent to a+c <= b over mathematical integers. Never compute unchecked machine a+c for admission: wrapping can admit an invalid pair. A strict proof establishes both call obligations, nonnegative intermediate/final values, no wraparound and conservation. Composition is not a promise of transactional I/O or failure atomicity for arbitrary effectful calls.

Local Z3 4.13.3.0 results:
- QF_LIA 7/7: sat, unsat, unsat, unsat, sat, sat, unsat; blob 8fe4e05a73c2474eaf53f78eaba6a20c12272c87.
- QF_BV 5/5: sat, unsat, unsat, sat, sat; blob d84b8558b348b480aa56d9d023f42fef2345eb9e.
Both committed blobs matched locally executed files. Solver verdicts are not independently checked certificates or generated-code proofs.

Standalone host references: exhaustive signed i8 triples 16,777,216 per execution; 357,760 admitted, 16,419,456 rejected, eight i64 edge cases. Java 21.0.12.1 and Clang 17 C++17 O2 and ASan/UBSan O1 all matched. Java blob f1b1af85deef75a740883db6f898528936dd414c; C++ blob 8118d26b6ec0e9de17666329bac9059861396573. Rust candidate blob d7700a645443a8b719034f5da0ba443e0c967577, NOT_EXECUTED (no local rustc). Sentinel -1 is host-reference convention only, not guest failure ABI.

Pinned comparison-only runtime contract candidates: composed-ok.atto blob 0065f7ff2d4656a117506627cc06d3ee4ace4102 (return 42); composed-second-pre-fail.atto blob 98b6a3deddb41c86ef42e846b32446ef7e2f44ac (second requires violation). Guest fixtures NOT_EXECUTED; exact functional postcondition and static admission remain separate obligations. Preserve existing affine VC checker; compose caller facts without silently trusting a weaker specification. No compiler/guest CI, native AOT or zero-GC claims.

Candidate host command: rustc --edition=2021 -C overflow-checks=yes tests/cbc-reference/cbc_two_withdrawals.rs -o /tmp/cbc-withdraw && /tmp/cbc-withdraw. NOT_EXECUTED. Integrate caller facts with #516 typed contract path; never elide a runtime guard solely from this model.
