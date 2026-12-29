# Downward task arena geometry: model qualification

These two existing SMT-LIB models express serialized, abstract integer geometry: a 1,048,576-byte memory boundary, 552-byte frame stride, and 64 eight-byte slots after a 40-byte header. The ordered ledger requires four UNSAT proof obligations and two SAT witness controls per model. Reproduce with `bash verification/formal/check-downward-task-arena.sh` using Z3 and GNU timeout. A solver failure, timeout, stderr or unexpected transcript fails the gate.

The models and proof assumptions are not changed. The source workflow executes this gate when the models, task planner or Wasm emitter changes. This is MODEL_ONLY: it does not establish that the actual emitter implements these transitions, that arbitrary writes cannot corrupt frames, that real allocation or scheduling is safe, or that the full compiler builds. Geometry or layout changes require manual model reconciliation and compiled guest differential tests. The solver installed by CI is the Ubuntu package, with its version recorded, rather than a pinned solver distribution.

Prior exact-main model execution: https://github.com/memebank/atto-ci/actions/runs/49161228573/job/151230351517. The checked-in gate itself requires separate execution before merge.
