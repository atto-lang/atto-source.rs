; Independent symbolic model of CheckedI32Source.hpp (linear interval rules).
; Mathematical integers; no claim of compiler refinement or multiplication proof.
(set-logic QF_LIA)
(define-fun min32 () Int (- 2147483648))
(define-fun max32 () Int 2147483647)
(define-fun i32 ((v Int)) Bool (and (<= min32 v) (<= v max32)))
(define-fun i64 ((v Int)) Bool (and (<= (- 9223372036854775808) v) (<= v 9223372036854775807)))
(define-fun mn ((a Int) (b Int)) Int (ite (<= a b) a b))
(define-fun mx ((a Int) (b Int)) Int (ite (>= a b) a b))
(define-fun inside ((l Int) (h Int) (v Int)) Bool (and (<= l v) (<= v h)))
(declare-const al Int)
(declare-const ah Int)
(declare-const bl Int)
(declare-const bh Int)
(declare-const x Int)
(declare-const y Int)
(declare-const k Int)
(assert (and (i32 al) (i32 ah) (i32 bl) (i32 bh) (i32 k) (inside al ah x) (inside bl bh y)))
; 1-2: add/sub interval containment.
(push) (assert (not (inside (+ al bl) (+ ah bh) (+ x y)))) (check-sat) (pop)
(push) (assert (not (inside (- al bh) (- ah bl) (- x y)))) (check-sat) (pop)
; 3: widened endpoint arithmetic and strict-bound adjustments cannot overflow i64.
(push) (assert (not (and (i64 (+ al bl)) (i64 (+ ah bh)) (i64 (- al bh)) (i64 (- ah bl)) (i64 (- k 1)) (i64 (+ k 1))))) (check-sat) (pop)
; 4-5: accepted interval bounds imply concrete i32 arithmetic safety.
(push) (assert (and (i32 (+ al bl)) (i32 (+ ah bh)))) (assert (not (i32 (+ x y)))) (check-sat) (pop)
(push) (assert (and (i32 (- al bh)) (i32 (- ah bl)))) (assert (not (i32 (- x y)))) (check-sat) (pop)
; 6-11: possible() never rules out a true concrete comparison.
(push) (assert (< x y)) (assert (not (< al bh))) (check-sat) (pop)
(push) (assert (<= x y)) (assert (not (<= al bh))) (check-sat) (pop)
(push) (assert (> x y)) (assert (not (> ah bl))) (check-sat) (pop)
(push) (assert (>= x y)) (assert (not (>= ah bl))) (check-sat) (pop)
(push) (assert (= x y)) (assert (not (and (<= al bh) (<= bl ah)))) (check-sat) (pop)
(push) (assert (distinct x y)) (assert (and (= al ah) (= bl bh) (= al bl))) (check-sat) (pop)
; 12-17: restrict() preserves concrete satisfying values, including endpoint NE.
(push) (assert (< x k)) (assert (not (inside al (mn ah (- k 1)) x))) (check-sat) (pop)
(push) (assert (<= x k)) (assert (not (inside al (mn ah k) x))) (check-sat) (pop)
(push) (assert (> x k)) (assert (not (inside (mx al (+ k 1)) ah x))) (check-sat) (pop)
(push) (assert (>= x k)) (assert (not (inside (mx al k) ah x))) (check-sat) (pop)
(push) (assert (= x k)) (assert (not (inside (mx al k) (mn ah k) x))) (check-sat) (pop)
(push) (assert (distinct x k)) (assert (not (inside (ite (= al k) (+ al 1) al) (ite (and (distinct al k) (= ah k)) (- ah 1) ah) x))) (check-sat) (pop)
; 18: join hull contains both paths.
(push) (assert (or (not (inside (mn al bl) (mx ah bh) x)) (not (inside (mn al bl) (mx ah bh) y)))) (check-sat) (pop)
; 19-22: counterexamples to mutated interval formulas.
(push) (assert (= al 0)) (assert (= ah 1)) (assert (= bl 0)) (assert (= bh 1)) (assert (= x 1)) (assert (= y 1)) (assert (not (inside (+ al bl) (+ al bh) (+ x y)))) (check-sat) (pop)
(push) (assert (= al 0)) (assert (= ah 1)) (assert (= bl 0)) (assert (= bh 1)) (assert (= x 0)) (assert (= y 1)) (assert (not (inside (- al bl) (- ah bl) (- x y)))) (check-sat) (pop)
(push) (assert (= al 0)) (assert (= ah 1)) (assert (= k 1)) (assert (= x 1)) (assert (not (inside al (mn ah (- k 1)) x))) (check-sat) (pop)
(push) (assert (= al 0)) (assert (= ah 0)) (assert (= bl 1)) (assert (= bh 1)) (assert (not (inside (mx al bl) (mn ah bh) x))) (check-sat) (pop)
