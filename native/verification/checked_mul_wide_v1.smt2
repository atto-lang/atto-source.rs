; Model only: signed i64 checked multiplication via exact signed 128-bit product.
; p is an arbitrary exact wide product, not a proof of a backend's multiply.
(set-logic QF_BV)
(declare-const p (_ BitVec 128))
(declare-const x (_ BitVec 64))
(define-fun lo () (_ BitVec 64) ((_ extract 63 0) p))
(define-fun hi () (_ BitVec 64) ((_ extract 127 64) p))
(define-fun fit () Bool (= hi (ite (bvslt lo (_ bv0 64)) (bvnot (_ bv0 64)) (_ bv0 64))))
(define-fun in-range () Bool (and (bvsge p #xffffffffffffffff8000000000000000) (bvsle p #x00000000000000007fffffffffffffff)))
; 1: sign-filled upper word iff mathematical signed-i64 range.
(push)(assert (distinct fit in-range))(check-sat)(pop)
; 2: admitted narrowing recovers the exact wide value.
(push)(assert fit)(assert (distinct ((_ sign_extend 64) lo) p))(check-sat)(pop)
; 3: multiplication by zero is always representable.
(push)(assert (= p (bvmul ((_ sign_extend 64) x) (_ bv0 128))))(assert (not fit))(check-sat)(pop)
; 4: multiplication by minus one overflows exactly at signed minimum.
(push)(assert (= p (bvmul ((_ sign_extend 64) x) (bvnot (_ bv0 128)))))(assert (distinct (not fit) (= x #x8000000000000000)))(check-sat)(pop)
; 5: multiplication by two fits exactly when x lies in the half-range.
(push)(assert (= p (bvmul ((_ sign_extend 64) x) (_ bv2 128))))(assert (distinct fit (and (bvsge x #xc000000000000000) (bvsle x #x3fffffffffffffff))))(check-sat)(pop)
; 6: mutant that accepts every wrapped product.
(push)(assert (not fit))(check-sat)(pop)
; 7: mutant that checks only upper word equals zero rejects valid negatives.
(push)(assert fit)(assert (distinct hi (_ bv0 64)))(check-sat)(pop)
; 8: mutant that accepts zero upper word ignores low-word sign.
(push)(assert (= hi (_ bv0 64)))(assert (not fit))(check-sat)(pop)
