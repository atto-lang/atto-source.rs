; Bounded packed row-major matmul fixture in tests/bounded-fp64-tensor.mjs.
; This is exact integer layout reasoning, not an IEEE-754 or allocator proof.
(set-logic QF_NIA)
(declare-const m Int)
(declare-const k Int)
(declare-const n Int)
(assert (and (<= 0 m) (<= m 3) (<= 0 k) (<= k 3) (<= 0 n) (<= n 3)))
(define-fun a0 () Int 1)
(define-fun b0 () Int (+ a0 (* m k)))
(define-fun c0 () Int (+ b0 (* k n)))
(define-fun end () Int (+ c0 (* m n)))
(define-fun cells () Int (+ end 1))
; Two canaries, each array slot comprises 8 bytes after the 8-byte header.
(push)
(assert (or (< cells 2) (> cells 32) (> (+ 8 (* 8 cells)) 264)))
(check-sat) ; UNSAT
(pop)
(declare-const i Int)
(declare-const j Int)
(declare-const t Int)
(push)
(assert (and (<= 0 i) (< i m) (<= 0 t) (< t k)))
(define-fun a () Int (+ a0 (* i k) t))
(assert (or (< a a0) (>= a b0)))
(check-sat) ; UNSAT
(pop)
(push)
(assert (and (<= 0 t) (< t k) (<= 0 j) (< j n)))
(define-fun b () Int (+ b0 (* t n) j))
(assert (or (< b b0) (>= b c0)))
(check-sat) ; UNSAT
(pop)
(push)
(assert (and (<= 0 i) (< i m) (<= 0 j) (< j n)))
(define-fun c () Int (+ c0 (* i n) j))
; Full output cell stays between input spans and right canary.
(assert (or (< c c0) (>= c end) (< (+ 8 (* 8 c)) (+ 8 (* 8 c0))) (> (+ 16 (* 8 c)) (+ 8 (* 8 end)))))
(check-sat) ; UNSAT
(pop)
(push)
(assert (and (> m 0) (> n 0) (= i (- m 1)) (= j (- n 1))))
; An off-by-one output mapping can hit the right canary.
(assert (= (+ c0 (* i n) j 1) end))
(check-sat) ; SAT (negative control)
(pop)
