(set-logic QF_LIA)
; Mathematical iteration order; not a compiler lowering proof.
(declare-const m Int)(declare-const c Int)(declare-const y Int)(declare-const x Int)
(declare-const m2 Int)(declare-const c2 Int)(declare-const y2 Int)(declare-const x2 Int)
(assert (and (<= 0 m 65535) (<= 0 c 1) (<= 0 y 3) (<= 0 x 3)))
(assert (and (<= 0 m2 65535) (<= 0 c2 1) (<= 0 y2 3) (<= 0 x2 3)))
(define-fun pos () Int (+ (* 32 m) (* 16 c) (* 4 y) x))
(define-fun pos2 () Int (+ (* 32 m2) (* 16 c2) (* 4 y2) x2))
(push)(assert (or (< pos 0) (>= pos 2097152)))(check-sat)(pop)
(push)(assert (= pos pos2))(assert (or (distinct m m2) (distinct c c2) (distinct y y2) (distinct x x2)))(check-sat)(pop)
(push)(assert (or (distinct (div pos 32) m) (distinct (mod (div pos 16) 2) c) (distinct (mod (div pos 4) 4) y) (distinct (mod pos 4) x)))(check-sat)(pop)
; At each nested-loop carry, the next output is at the next ordinal.
(push)(assert (< x 3))(assert (distinct (+ (* 32 m) (* 16 c) (* 4 y) (+ x 1)) (+ pos 1)))(check-sat)(pop)
(push)(assert (= x 3))(assert (< y 3))(assert (distinct (+ (* 32 m) (* 16 c) (* 4 (+ y 1))) (+ pos 1)))(check-sat)(pop)
(push)(assert (= x 3))(assert (= y 3))(assert (= c 0))(assert (distinct (+ (* 32 m) 16) (+ pos 1)))(check-sat)(pop)
(push)(assert (= x 3))(assert (= y 3))(assert (= c 1))(assert (< m 65535))(assert (distinct (* 32 (+ m 1)) (+ pos 1)))(check-sat)(pop)
; Negative control: omission of channel stride admits distinct equal ordinals.
(push)(assert (= m m2))(assert (= y y2))(assert (= x x2))(assert (distinct c c2))(assert (= (+ (* 32 m) (* 4 y) x) (+ (* 32 m2) (* 4 y2) x2)))(check-sat)(pop)
