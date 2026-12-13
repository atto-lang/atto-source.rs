# Agent diagnostics and repair recheck — closed browser compiler slice

Forward port of the diagnostic/report and repair-recheck subset of #1010, after
the portable name check merged in #1818. The scalar rewrite and callable
footprint features in #1010 remain separate, not superseded by this work.

- `attoc --diagnostics-v1 FILE UNIT COMPILER_GIT_SHA`: conservative start-only report.
- `attoc --diagnostics-v2 FILE UNIT COMPILER_GIT_SHA`: typed detail only for the
  checker-owned return mismatch and moved-value access.
- `attoc --diagnostics-recheck-v1 ORIGINAL CANDIDATE UNIT COMPILER_GIT_SHA PLAN_SHA256`:
  compiles both exact source buffers in pinned POSIX mode, requires rejected
  original, emits a declaration of before/after outcomes. No workspace writes.

The compiler SHA and plan digest are caller declarations, not attestation.
No automated edit authority, proof of semantic equivalence or profile PASS.
The existing portable JSONL check remains unchanged.
