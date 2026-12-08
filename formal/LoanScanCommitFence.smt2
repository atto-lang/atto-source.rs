; Atomic stable-snapshot loan scan commit fence, reference only.
; A writer changes one slot and advances a nonwrapping epoch atomically.
; Snapshot token records epoch and observed array at capture. Commit compares
; epoch and performs the move/suspend atomically; no memory-ordering claim.
(set-logic QF_AUFLIA)
(declare-const MAX Int)
(declare-const epoch Int)
(declare-const token Int)
(declare-const table (Array Int Int))
(declare-const snapshot (Array Int Int))
(declare-const slot Int)
(declare-const i Int)
(declare-const root Int)
(declare-const owner Int)
(declare-const suspend Bool)
(assert (and (> MAX 0) (<= 0 token epoch MAX) (>= slot 0) (>= i 0) (>= root 0) (>= owner (- 1))))
; Relational invariant at an arbitrary observed slot.
(assert (=> (= token epoch) (= (select snapshot i) (select table i))))
(define-fun write-ok () Bool (< epoch MAX))
(define-fun next-epoch () Int (ite write-ok (+ epoch 1) epoch))
(define-fun next-table () (Array Int Int) (ite write-ok (store table slot owner) table))
(define-fun conflict ((v Int)) Bool (ite suspend (>= v 0) (= v root)))
; Successful write invalidates every previously captured token.
(push) (assert write-ok) (assert (= token next-epoch)) (check-sat) (pop)
; Denied write preserves state including the epoch.
(push) (assert (not write-ok)) (assert (or (distinct next-epoch epoch) (distinct next-table table))) (check-sat) (pop)
; Epoch equality implies snapshot equality after either write outcome.
(push) (assert (= token next-epoch)) (assert (distinct (select snapshot i) (select next-table i))) (check-sat) (pop)
; A clear scan and a current token imply no conflict at arbitrary slot i.
(push) (assert (= token epoch)) (assert (not (conflict (select snapshot i)))) (assert (conflict (select table i))) (check-sat) (pop)
; The epoch never decreases or exceeds the cap.
(push) (assert (or (< next-epoch epoch) (> next-epoch MAX))) (check-sat) (pop)
; Nonselected slots are preserved by a successful update.
(push) (assert (distinct i slot)) (assert (distinct (select next-table i) (select table i))) (check-sat) (pop)
; Nonvacuity: a writer can publish a conflicting loan after capture.
(push) (assert (= token epoch)) (assert (= slot i)) (assert write-ok) (assert (not (conflict (select snapshot i)))) (assert (= owner root)) (assert (conflict (select next-table i))) (check-sat) (pop)
; Nonvacuity: a current clear token can commit without intervening write.
(push) (assert (= token epoch)) (assert (not (conflict (select snapshot i)))) (check-sat) (pop)
; Mutation: omitting the comparison permits stale clear scan after a write.
(push) (assert (= token epoch)) (assert (= slot i)) (assert write-ok) (assert (not (conflict (select snapshot i)))) (assert (= owner root)) (assert (conflict (select next-table i))) (assert (distinct token next-epoch)) (check-sat) (pop)
; Mutation: a writer that fails to advance the epoch leaves a stale token current.
(push) (assert (= token epoch)) (assert (= slot i)) (assert write-ok) (assert (not (conflict (select snapshot i)))) (assert (= owner root)) (assert (conflict (select next-table i))) (assert (= token epoch)) (check-sat) (pop)
; Mutation: wrap the epoch to zero at MAX, authenticating an old token.
(push) (assert (= epoch MAX)) (assert (= token 0)) (assert (= slot i)) (assert (not (conflict (select snapshot i)))) (assert (= owner root)) (assert (conflict (select (store table slot owner) i))) (check-sat) (pop)
