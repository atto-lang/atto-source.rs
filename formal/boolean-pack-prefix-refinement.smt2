; Abstract prefix refinement of eager Boolean literal-pack materialization.
; A pure reduction is unobservable until all reached elements have evaluated.
; This is not a proof of the compiler or of array allocation behavior.
(set-logic QF_LIA)
(declare-const n Int)
(declare-const t Int)
(declare-const stopped Bool)
(declare-const reached Int)
(declare-const fault Bool)
(declare-const value Bool)
(declare-const op Int)
(declare-const fold Bool)
(assert (and (<= 0 t) (<= t n) (<= 0 n) (<= 0 reached) (<= 0 op) (<= op 2)))
; op 0 AND, 1 OR, 2 XOR. n counts successful evaluations.
(define-fun summary ((count Int) (truths Int)) Bool
 (ite (= op 0) (= count truths) (ite (= op 1) (> truths 0) (= (mod truths 2) 1))))
(assert (= fold (summary n t)))
(assert (= reached (+ n (ite stopped 1 0))))
(define-fun go () Bool (not stopped))
(define-fun success () Bool (and go (not fault)))
(define-fun n2 () Int (+ n (ite success 1 0)))
(define-fun t2 () Int (+ t (ite (and success value) 1 0)))
(define-fun reached2 () Int (+ reached (ite go 1 0)))
(define-fun stopped2 () Bool (or stopped (and go fault)))
(define-fun fold2 () Bool (ite success
 (ite (= op 0) (and fold value) (ite (= op 1) (or fold value) (xor fold value))) fold))
; Every eager step preserves the materialized-prefix summary.
(push)(assert (distinct fold2 (summary n2 t2)))(check-sat)(pop)
; Every eager step preserves count and fault-prefix invariants.
(push)(assert (or (< t2 0) (> t2 n2) (distinct reached2 (+ n2 (ite stopped2 1 0)))))(check-sat)(pop)
; A prior fault is absorbing; no extra evaluation or result change.
(push)(assert stopped)(assert (or (distinct reached2 reached) (distinct fold2 fold) (not stopped2)))(check-sat)(pop)
; A reached fault is counted once and does not update the successful prefix.
(push)(assert go)(assert fault)(assert (or (not stopped2) (distinct reached2 (+ reached 1)) (distinct n2 n) (distinct fold2 fold)))(check-sat)(pop)
; A decisive value must not skip later materialization effects or failures.
(push)(assert go)(assert (or (and (= op 0) (not fold)) (and (= op 1) fold)))
 (assert (distinct reached2 (+ reached 1)))(check-sat)(pop)
; Negative control: lazy materialization skips a later fault after false AND.
(push)(assert (= op 0))(assert (not fold))(assert go)(assert fault)(assert stopped2)(check-sat)(pop)
; Negative control: lazy materialization skips a later effect after true OR.
(push)(assert (= op 1))(assert fold)(assert go)(assert (not fault))(assert (> reached2 reached))(check-sat)(pop)
