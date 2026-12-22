# P0 compiler visibility qualification

Tracks #2308, atto-lang/atto-spec#998 and draft atto-lang/atto-spec#999.

Backend focus: Reconcile #353, #395, #272 and guest export metadata.

Audit current parser, resolver, HIR, linker and code generation before modifying implementation. Preserve existing merged spec #9/#68/#99/#102/#108/#277/#311. Private defaults, pub[pkg], pub and export are distinct from lexical internal, foreign external, protected and final. Authenticate package identity; intersect enclosing visibility. Never silently weaken unsupported constructs.

## Required executable tests
- Same namespace private access; sibling namespace private denial.
- Same package pub[pkg] access; different package denial including forged identity.
- Public exported access across packages; unexported access denial where export required.
- Class-private, protected receiver and final assignment checks.
- Alias, reexport, generic, inheritance, reflection, FFI and hotload non-escalation.
- Static and dynamic linkage/dispatch preserve checks; no accidental native ABI export.
- Full AOT, zero-GC, ownership and actor isolation preserved for supported profiles.

Use shared conformance draft atto-lang/atto-platform-conformance#2357. Report exact-head positive and negative guest results, no artifact on rejection, or explicit UNSUPPORTED/NOT_IMPLEMENTED/NOT_EXECUTED. Reconcile existing PRs before implementation; no merge before independent review.

Design only; NOT_EXECUTED. AI provenance: ChatGPT GPT-6.2 Sol.
