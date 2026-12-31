; Signed checked i64 addition: reassociation preserves value and definedness
; only when both evaluation orders have representable intermediate sums.
(set-logic QF_BV)
(declare-const a (_ BitVec 64))
(declare-const b (_ BitVec 64))
(declare-const c (_ BitVec 64))
(define-fun widen ((v (_ BitVec 64))) (_ BitVec 66) ((_ sign_extend 2) v))
(define-fun fits ((v (_ BitVec 66))) Bool (= v (widen ((_ extract 63 0) v))))
(define-fun ab () (_ BitVec 66) (bvadd (widen a) (widen b)))
(define-fun bc () (_ BitVec 66) (bvadd (widen b) (widen c)))
(define-fun total () (_ BitVec 66) (bvadd ab (widen c)))
(define-fun left-ok () Bool (and (fits ab) (fits total)))
(define-fun right-ok () Bool (and (fits bc) (fits total)))
; Safe guard: if the final sum fits, equal intermediate admission gives equal definedness.
(push) (assert (= (fits ab) (fits bc))) (assert (distinct left-ok right-ok)) (check-sat) (pop)
; On both defined executions, wrapped result equals the exact mathematical sum.
(push) (assert left-ok) (assert right-ok)
(assert (or (distinct (bvadd (bvadd a b) c) ((_ extract 63 0) total))
            (distinct (bvadd a (bvadd b c)) ((_ extract 63 0) total))))
(check-sat) (pop)
; Both directions of the unsafe transformation have concrete witnesses.
(push) (assert left-ok) (assert (not right-ok)) (check-sat) (pop)
(push) (assert right-ok) (assert (not left-ok)) (check-sat) (pop)
; Nonvacuity: both evaluation orders can succeed.
(push) (assert left-ok) (assert right-ok) (check-sat) (pop)
; Both cannot trap if the final mathematical sum fits.
(push) (assert (fits total)) (assert (not (fits ab))) (assert (not (fits bc))) (check-sat) (pop)
