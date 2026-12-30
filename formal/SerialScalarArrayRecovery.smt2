; Independent two-attempt reference model. No compiler or exception-engine proof.
(set-logic QF_AUFBV)
(declare-const n (_ BitVec 64))
(declare-const i (_ BitVec 64))
(declare-const j (_ BitVec 64))
(declare-const v (_ BitVec 64))
(declare-const w (_ BitVec 64))
(declare-const old (Array (_ BitVec 64) (_ BitVec 64)))
(declare-const k (_ BitVec 64))
(assert (bvule n (_ bv32 64)))
(define-fun ok ((x (_ BitVec 64))) Bool (and (bvsge x (_ bv0 64)) (bvslt x n)))
(define-fun step ((a (Array (_ BitVec 64) (_ BitVec 64))) (x (_ BitVec 64)) (y (_ BitVec 64))) (Array (_ BitVec 64) (_ BitVec 64)) (ite (ok x) (store a x y) a))
(define-fun first () (Array (_ BitVec 64) (_ BitVec 64)) (step old i v))
(define-fun second () (Array (_ BitVec 64) (_ BitVec 64)) (step first j w))
; Rejection can be deleted from a history at an arbitrary prefix.
(push) (assert (and (not (ok i)) (distinct second (step old j w)))) (check-sat) (pop)
; A rejection cannot erase an earlier accepted mutation.
(push) (assert (and (ok i) (not (ok j)) (distinct (select second i) v))) (check-sat) (pop)
; Accepted write after rejection remains effective.
(push) (assert (and (not (ok i)) (ok j) (distinct (select second j) w))) (check-sat) (pop)
; Last admitted write wins independently for every observed cell.
(push) (assert (distinct (select second k) (ite (and (ok j) (= j k)) w (ite (and (ok i) (= i k)) v (select old k))))) (check-sat) (pop)
; Distinct admitted writes commute.
(push) (assert (and (ok i) (ok j) (distinct i j) (distinct second (step (step old j w) i v)))) (check-sat) (pop)
; Both rejected writes preserve the entire state.
(push) (assert (and (not (ok i)) (not (ok j)) (distinct second old))) (check-sat) (pop)
; Non-vacuity: same-cell admitted writes differ when reordered.
(push) (assert (and (ok i) (ok j) (= i j) (distinct v w) (distinct second (step (step old j w) i v)))) (check-sat) (pop)
; A mutant restoring the pre-try snapshot after a later rejected write loses an accepted prefix.
(push) (assert (and (ok i) (not (ok j)) (distinct (select second i) (select old i)))) (check-sat) (pop)
