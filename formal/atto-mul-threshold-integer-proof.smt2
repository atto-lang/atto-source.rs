; Mathematical refinement of unsigned-magnitude checked signed multiplication.
; Each quotient/remainder pair is the Euclidean decomposition of the limit.
; This proves the integer theorem at arbitrary width, instantiated with i64 bounds.
; Machine unsigned division and conversion are separate obligations below.
(set-logic QF_NIA)
(set-option :timeout 5000)
(declare-const x Int)
(declare-const y Int)
(declare-const q Int)
(declare-const r Int)
(declare-const L Int)
(assert (and (>= x 0) (> y 0) (>= q 0) (>= r 0) (< r y) (= L (+ (* q y) r))))
; If x <= quotient, multiplication fits. If x > quotient, it does not.
(push)(assert (<= x q))(assert (> (* x y) L))(check-sat)(pop)
(push)(assert (> x q))(assert (<= (* x y) L))(check-sat)(pop)
; Exact i64 sign-dependent bounds, using integer magnitude of both operands.
(declare-const a Int)(declare-const b Int)
(define-fun M () Int 9223372036854775808)
(define-fun A () Int (ite (< a 0) (- a) a))
(define-fun B () Int (ite (< b 0) (- b) b))
(define-fun negative () Bool (xor (< a 0) (< b 0)))
(define-fun limit () Int (ite negative M (- M 1)))
(define-fun product () Int (* a b))
(define-fun fits () Bool (and (<= (- M) product) (< product M)))
(assert (and (<= (- M) a) (< a M) (<= (- M) b) (< b M)))
(push)(assert (or (< A 0) (> A M) (< B 0) (> B M)))(check-sat)(pop)
(push)(assert (distinct product (ite negative (- (* A B)) (* A B))))(check-sat)(pop)
(push)(assert (distinct fits (<= (* A B) limit)))(check-sat)(pop)
(push)(assert (or (= a 0) (= b 0)))(assert (or (not fits) (distinct product 0)))(check-sat)(pop)
; Connect Euclidean lemma to exact signed inputs, including the asymmetric limit.
(push)(assert (= x A))(assert (= y B))(assert (= L limit))(assert (distinct fits (<= x q)))(check-sat)(pop)
; Negative controls: symmetric positive limit rejects MIN*1; unsigned magnitude wrap not acceptable.
(push)(assert (= a (- M)))(assert (= b 1))(assert fits)(assert (> (* A B) (- M 1)))(check-sat)(pop)
(push)(assert (= a (- M)))(assert (= b (- 1)))(assert (not fits))(check-sat)(pop)
; Nonvacuity: exact endpoint accepted and threshold decomposition has a witness.
(push)(assert (= a (- M)))(assert (= b 1))(assert (= x A))(assert (= y B))(assert (= L limit))(assert fits)(assert (= x q))(check-sat)(pop)
