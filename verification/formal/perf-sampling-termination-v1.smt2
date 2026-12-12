; Widened power-of-two ghost step model; abstract algorithm, not lowering.
(set-logic QF_BV)
(declare-const d (_ BitVec 128))
(declare-const j (_ BitVec 128))
(define-fun max64 () (_ BitVec 128) (_ bv9223372036854775807 128))
(define-fun domain () Bool (and (bvuge d (_ bv2 128)) (bvule d (_ bv65536 128)) (bvule j (_ bv62 128))))
(define-fun step () (_ BitVec 128) (bvshl d j))
; A reached step is no larger than the nonnegative signed-i64 key.
(push) (assert domain) (assert (bvule step max64)) (assert (bvuge j (_ bv62 128))) (check-sat) (pop)
; Doubling advances the ghost exponent exactly.
(push) (assert domain) (assert (bvult j (_ bv62 128))) (assert (distinct (bvadd step step) (bvshl d (bvadd j (_ bv1 128))))) (check-sat) (pop)
; Nonterminal halving is exact.
(push) (assert domain) (assert (bvugt j (_ bv0 128))) (assert (distinct (bvlshr step (_ bv1 128)) (bvshl d (bvsub j (_ bv1 128))))) (check-sat) (pop)
; Every nonterminal step remains at least the original divisor after halving.
(push) (assert domain) (assert (bvugt j (_ bv0 128))) (assert (bvult (bvlshr step (_ bv1 128)) d)) (check-sat) (pop)
; At the terminal step, halving strictly drops below the divisor.
(push) (assert domain) (assert (= j (_ bv0 128))) (assert (bvuge (bvlshr step (_ bv1 128)) d)) (check-sat) (pop)
; The maximum allowed exponent is reachable for d=2.
(push) (assert domain) (assert (= d (_ bv2 128))) (assert (= j (_ bv61 128))) (assert (bvule step max64)) (check-sat) (pop)
; Removing the signed-i64 bound admits the overflow exponent.
(push) (assert domain) (assert (= d (_ bv2 128))) (assert (= j (_ bv62 128))) (assert (bvugt step max64)) (check-sat) (pop)
