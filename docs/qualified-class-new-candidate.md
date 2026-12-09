# Qualified ordinary-class .new candidate

This draft admits a bounded normal typed path for .new on an unshadowed ordinary class with an explicit constructor and only int/bool/float/nominal-enum fields and constructor formals. It preserves the normal new-object call, including arity, nominal enum checking, argument evaluation and actor isolation. Fresh-root permission requires the exact generated constructor call identity, not merely method spelling. Local value receivers, unresolved names, actor/enum owners and unsupported shapes reject. The L3 exporter may remain unavailable for MethodCall ASTs; no exporter, zero-GC, native AOT, general constructor alias, or cross-backend parity is claimed.

The existing val mut migration (#102) is separate, on hold. Direct C(args) and .make are separate stages; legacy static factory semantics are not changed. Existing constructor visibility, allocation and destruction rules are unchanged; this patch does not certify them.

Added source-level Rust tests and a positive guest fixture. No compiler execution was possible in the authoring session; diagnostics, frontend interactions and both guest backends require actual exact-head CI. Companion: atto-spec#407, atto-platform-conformance#799, atto-source.rs#918.
