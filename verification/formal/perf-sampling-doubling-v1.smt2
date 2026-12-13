; Abstract induction obligations for nonnegative sampling by doubling/subtraction.
; Mathematical integers; ghost multiplier m tracks step=d*m (not modeled as
; nonlinear multiplication here). Doubling preserves that relation; descending
; halves preserve it when m is a power of two greater than one.
(set-logic QF_LIA)
(declare-const k Int)
(declare-const d Int)
(declare-const s Int)
(declare-const r Int)
(declare-const h Int)
(define-fun max64 () Int 9223372036854775807)
(define-fun admitted () Bool (and (<= 0 k) (<= k max64) (<= 2 d) (<= d 65536) (<= d k)))
(define-fun next-r () Int (ite (>= r s) (- r s) r))
; Initial step is in range.
(push) (assert admitted) (assert (not (and (<= d k) (<= k max64)))) (check-sat) (pop)
; Doubling guarded by step <= floor(k/2) never overflows or exceeds key.
(push) (assert admitted) (assert (<= d s)) (assert (<= s (div k 2))) (assert (or (> (+ s s) max64) (> (+ s s) k) (<= (+ s s) s))) (check-sat) (pop)
; Exit from doubling gives key strictly less than 2*step.
(push) (assert admitted) (assert (<= d s)) (assert (<= s k)) (assert (> s (div k 2))) (assert (>= k (+ s s))) (check-sat) (pop)
; Conditional subtraction preserves nonnegativity and yields remainder < step.
(push) (assert (<= 1 s)) (assert (<= 0 r)) (assert (< r (+ s s))) (assert (or (< next-r 0) (>= next-r s))) (check-sat) (pop)
; At nonterminal exact halving, remainder is < twice the next step.
(push) (assert (<= 1 h)) (assert (= s (+ h h))) (assert (<= 0 r)) (assert (< r (+ s s))) (assert (>= next-r (+ h h))) (check-sat) (pop)
; Terminal step d produces a canonical remainder in [0,d).
(push) (assert (= s d)) (assert (<= 1 d)) (assert (<= 0 r)) (assert (< r (+ s s))) (assert (or (< next-r 0) (>= next-r d))) (check-sat) (pop)
; Mutation: remove the doubling guard, overflow is reachable.
(push) (assert admitted) (assert (<= d s)) (assert (<= s k)) (assert (> (+ s s) max64)) (check-sat) (pop)
; Mutation: omit subtraction, invalid terminal remainder is reachable.
(push) (assert (= s d)) (assert (<= 2 d)) (assert (<= 0 r)) (assert (< r (+ s s))) (assert (>= r d)) (check-sat) (pop)
