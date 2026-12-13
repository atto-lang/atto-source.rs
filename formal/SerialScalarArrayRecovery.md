# Serial scalar-array recovery reference

Two arbitrary signed i64 indices and replacement values, arbitrary logical storage, length 0..32. Six UNSAT queries establish deletion of a rejected attempt at any prefix, preservation of prior admitted write on rejection, successful write after rejection, per-cell last-admitted-write rule, distinct-write commutation and double-rejection state preservation. Two SAT controls establish same-cell noncommutation and detect a hypothetical rollback-to-pre-try snapshot mutant. The arbitrary prefix permits inductive reuse of the rejection identity; no claim of general exception-machine verification.

Local executed Z3 4.13.3.0: six UNSAT then two SAT. SHA256 8686c7037253cbdd2af342624fd8244583263ebd81624576ecb9a3eb9fd42d31; Git blob 64675f87b76727891b5bfd0cf3a328cccd7e4c97. Re-run: z3 formal/SerialScalarArrayRecovery.smt2.

This is an independent abstract reference, not a proof of parser, typed IR, guest exception traces, native AOT, allocation or ownership. Actual compiled guest prefix-preservation and skipped-suffix checks are separate required evidence.
