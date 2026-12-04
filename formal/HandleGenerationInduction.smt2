; One slot, arbitrary generation bound. State 0=free, 1=live, 2=quarantined.
; h represents any previously issued and retired generation in this slot.
(set-logic QF_LIA)
(declare-const m Int)
(declare-const g Int)
(declare-const h Int)
(declare-const s Int)
(declare-const t Int)
(declare-const q Int)
(define-fun inv ((g Int) (s Int)) Bool
 (and (<= 2 m) (<= 1 g) (<= g m) (<= 0 s) (<= s 2)
      (=> (= s 2) (= g m))))
(define-fun retired ((h Int) (g Int) (s Int)) Bool
 (and (<= 1 h) (or (< h g) (and (= s 2) (= h g)))))
; allocate from free, release live (increment or quarantine), otherwise stutter.
(define-fun step () Bool
 (or (and (= s 0) (= t 1) (= q g))
     (and (= s 1) (< g m) (= t 0) (= q (+ g 1)))
     (and (= s 1) (= g m) (= t 2) (= q g))
     (and (= t s) (= q g))))
; base invariant
(push) (assert (<= 2 m)) (assert (not (inv 1 0))) (check-sat) (pop)
; induction
(push) (assert (inv g s)) (assert step) (assert (not (inv q t))) (check-sat) (pop)
; generations never decrease
(push) (assert (inv g s)) (assert step) (assert (< q g)) (check-sat) (pop)
; old retired generations remain retired
(push) (assert (inv g s)) (assert (retired h g s)) (assert step) (assert (not (retired h q t))) (check-sat) (pop)
; any retired generation is excluded from admission
(push) (assert (inv g s)) (assert (retired h g s)) (assert (= s 1)) (assert (= h g)) (check-sat) (pop)
; release retires the generation just issued
(push) (assert (inv g s)) (assert (= s 1)) (assert step) (assert (not (= t 1))) (assert (not (retired g q t))) (check-sat) (pop)
; quarantine absorbing
(push) (assert (inv g s)) (assert (= s 2)) (assert step) (assert (not (= t 2))) (check-sat) (pop)
; negative controls: wrap, missing live predicate, skipped increment
(push) (assert (= m 3)) (assert (= g m)) (assert (= q 1)) (assert (< q g)) (check-sat) (pop)
(push) (assert (inv g s)) (assert (= s 0)) (assert (= h g)) (check-sat) (pop)
(push) (assert (inv g s)) (assert (= s 1)) (assert (< g m)) (assert (= q g)) (assert (= t 0)) (assert (not (retired g q t))) (check-sat) (pop)
