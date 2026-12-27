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

## Addendum — execution audit 2026-12-12 (append-only)

This addendum executes the standalone host references pinned above. Earlier text in this file is unchanged. These are host programs, **not** Atto guest execution, compiler evidence or generated-code proofs.

Machine: macOS 26.7.3 arm64. Run on the exact PR heads: java `ab1bb64c`, rs `fcfe7c14`, llvm `6bb4a8de`. Blobs executed, each matching the blob pinned above where one is pinned:

| Program | Blob |
|---|---|
| `CbcTwoWithdrawals.java` | `f1b1af85deef75a740883db6f898528936dd414c` |
| `cbc_two_withdrawals.rs` | `d7700a645443a8b719034f5da0ba443e0c967577` |
| `cbc_two_withdrawals.cpp` | `8118d26b6ec0e9de17666329bac9059861396573` |
| `CbcAffineWithdrawV1.java` | `d8d700dd107081dc6f67ea3cafb992c8ab2648e4` |
| `affine_withdraw_v1.rs` | `64662b5201384b8e4b520278ba67b9e08cb5f99e` |
| `affine_withdraw_v1.cpp` | `a152ae368c03c9ba4abd3d5943bb08c9f8922f77` |

**Two-withdrawal reference.**
- The Rust candidate host command recorded above as NOT_EXECUTED was run verbatim: `rustc --edition=2021 -C overflow-checks=yes` (rustc 1.98.0). It is now **EXECUTED**: exit 0, output `valid=357760 invalid=16419456 edges=8`.
- Java (OpenJDK 21.0.12, `javac` then `java`) and C++ (Apple clang 21.0.0) produced byte-identical output, SHA-256 `99ba235e53bb0d5ca4c3a22ce74687e67152a33a278d4cc26b264e2f5b8d0f8b`.
- C++ builds used: C++17 at -O2; C++17 at -O1 with ASan, UBSan and `-fno-sanitize-recover=all`; and C++20 at -O2 with ASan and UBSan. All used `-Wall -Wextra`, the C++17 builds also with `-Werror`. Rust was also built with `-D warnings`. No sanitizer reports, and no warnings under `-Werror` / `-D warnings`.
- Hand check of the admitted count: the triples in [0,127]³ with a + c ≤ b number C(130,3) = 357,760. That leaves 256³ − 357,760 = 16,419,456 rejected.

**Affine VC producer.**
- All three languages emit the same 12 VC envelopes byte for byte, SHA-256 `4f31a52b8accdd78800d39cc397c4f5dac60ee742678f53f0eceb9d3da4ac2b4`. These are bounds {i64::MAX, 0, 7} × {without, with} the `a ≤ b` relation × {lower, upper} goal.
- Each envelope was checked independently in two ways:
  - an exact BigInt checker, separate from the producers. It requires nonnegative weights, an exact coefficient match on `b` and `a`, a goal constant ≥ the combined constant, and a witness that satisfies the assumptions. For a counterexample, the point must satisfy every assumption and violate the goal.
  - z3 5.5.0 (QF_LIA, assumptions ∧ ¬goal).
- Results: 10 `combination` certificates are valid (z3 UNSAT). 2 `counterexample` points are valid (z3 SAT): `lower` without the relation at bounds i64::MAX and 7.
- Lower without the relation at bound 0 is correctly a proof: there `a` is forced to 0.
- Mutation controls: the checker rejects a dropped weight, a negative weight, a counterexample that satisfies the goal, and a claimed proof of the false lower VC.

**Status.** Host-reference parity across Java, Rust and C++: **TESTED** (exhaustive over the stated i8 domain plus 8 i64 edges). Affine VC certificates: **PROVEN** within the stated linear-integer theory and assumptions, independently checked. Out of scope, still **NOT_EXECUTED**: guest fixtures (`composed-ok.atto`, `composed-second-pre-fail.atto`), CBC01–CBC20 backend rows, compiler admission, lowering and machine-range proofs. Hosted CI replay of these host programs has not been run.
