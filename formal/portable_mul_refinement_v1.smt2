; Width-64 integer lemma decomposition for checked wrapping multiplication.
; This proves the mathematical argument under explicit machine semantics:
; p is the exact product, r is its signed 64-bit wrap, r-p is a multiple
; of 2^64, and q,t are the truncating signed quotient/remainder of r/a.
; It is not a proof of code generation or a single bit-blasted BV theorem.
(set-logic QF_LIA)
(define-fun M () Int 18446744073709551616)
(define-fun H () Int 9223372036854775808)
(declare-const a Int)
(declare-const p Int)
(declare-const r Int)
(declare-const k Int)
(declare-const t Int)
(assert (and (<= (- H) a) (< a H)))
(assert (and (<= (- H) r) (< r H)))
(assert (= (- r p) (* M k)))
; If quotient equals b, then r = a*b + t = p+t, and |t|<|a|.
; A bounded remainder cannot be a nonzero multiple of 2^64.
(push)
(assert (distinct a 0))
(assert (= (- r p) t))
(assert (< (- (ite (< a 0) (- a) a)) t))
(assert (< t (ite (< a 0) (- a) a)))
(assert (distinct r p))
(check-sat)
(pop)
; No two signed representatives differing by 2^64 are both in range.
(push)
(assert (and (<= (- H) p) (< p H)))
(assert (distinct p r))
(check-sat)
(pop)
; Mutant: if the remainder bound is omitted, an aliased product is possible.
(push)
(assert (= a 1))
(assert (= (- r p) t))
(assert (distinct r p))
(check-sat)
(pop)
; Mutant: if modular congruence is replaced by an unconstrained residual,
; a small residual can hide a different product. Use separate variables.
(declare-const pBad Int)
(push)
(assert (= a 2))
(assert (= (- r pBad) 1))
(assert (distinct r pBad))
(check-sat)
(pop)
