; Adjacent strict compare-exchange reference, mathematical signed i64 values.
; Threshold homomorphism plus exhaustive binary network checks establishes
; ordering for the same fixed network, not actual emitter refinement.
(set-logic QF_LIA)
(declare-const x Int)
(declare-const y Int)
(declare-const t Int)
(declare-const descending Bool)
(assert (and (<= (- 9223372036854775808) x 9223372036854775807) (<= (- 9223372036854775808) y 9223372036854775807)))
(define-fun swap () Bool (ite descending (< x y) (> x y)))
(define-fun l () Int (ite swap y x))
(define-fun r () Int (ite swap x y))
(define-fun bit ((v Int)) Int (ite (> v t) 1 0))
(define-fun bswap () Bool (ite descending (< (bit x) (bit y)) (> (bit x) (bit y))))
; Threshold projection commutes with strict compare-exchange in either direction.
(push) (assert (or (distinct (bit l) (ite bswap (bit y) (bit x))) (distinct (bit r) (ite bswap (bit x) (bit y))))) (check-sat) (pop)
; Local order and permutation.
(push) (assert (not (ite descending (>= l r) (<= l r)))) (check-sat) (pop)
(push) (assert (not (or (and (= l x) (= r y)) (and (= l y) (= r x))))) (check-sat) (pop)
; Strict compare preserves equal-key order (no equal-key swap).
(push) (assert (= x y)) (assert swap) (check-sat) (pop)
; Boolean constant write optimization equals swap for both directions.
(push) (assert (and (<= 0 x 1) (<= 0 y 1))) (assert (or (distinct l (ite swap (ite descending 1 0) x)) (distinct r (ite swap (ite descending 0 1) y)))) (check-sat) (pop)
; Mutation: non-strict comparator swaps equal elements.
(push) (assert (= x y)) (assert (ite descending (<= x y) (>= x y))) (check-sat) (pop)
; Mutation: unconditional Boolean writes destroy a valid input pair.
(push) (assert (and (= x 0) (= y 0))) (assert (or (distinct l (ite descending 1 0)) (distinct r (ite descending 0 1)))) (check-sat) (pop)
