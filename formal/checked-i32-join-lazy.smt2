(set-logic QF_LIA)
(declare-const a Int)
(declare-const b Int)
(declare-const c Int)
(declare-const d Int)
(declare-const x Int)
(define-fun lo () Int (ite (<= a c) a c))
(define-fun hi () Int (ite (>= b d) b d))
(assert (and (<= (- 2147483648) a b 2147483647) (<= (- 2147483648) c d 2147483647)))
; Sound join for either predecessor.
(push) (assert (or (<= a x b) (<= c x d))) (assert (not (<= lo x hi))) (check-sat) (pop)
; Hull itself stays inside representable domain.
(push) (assert (not (<= (- 2147483648) lo hi 2147483647))) (check-sat) (pop)
; Intersection of predecessors is not an admissible replacement for join.
(push) (assert (<= a x b)) (assert (not (<= c x d))) (check-sat) (pop)
; A condition with a false left operand must not demand its right operand.
; x+1 is unsafe at MAX, but the left guard is false there.
(push) (assert (= x 2147483647)) (assert (< x 2147483647)) (assert (> (+ x 1) 2147483647)) (check-sat) (pop)
; Removing the left guard exposes the concrete overflow witness.
(push) (assert (= x 2147483647)) (assert (> (+ x 1) 2147483647)) (check-sat) (pop)
