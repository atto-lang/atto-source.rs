; Absolute residue mask membership (compiler-side labels checked).
(set-logic QF_BV)
(declare-const lo (_ BitVec 64))
(declare-const hi (_ BitVec 64))
(declare-const x (_ BitVec 64))
(declare-const y (_ BitVec 64))
(declare-const low (_ BitVec 64))
(declare-const high (_ BitVec 64))
(define-fun inside ((v (_ BitVec 64))) Bool (and (bvsle lo v) (bvsle v hi)))
(define-fun residue ((v (_ BitVec 64))) (_ BitVec 64) (bvand v (_ bv127 64)))
(define-fun shift () (_ BitVec 64) (bvand x (_ bv63 64)))
(define-fun word () (_ BitVec 64) (ite (= (bvand x (_ bv64 64)) (_ bv0 64)) low high))
(define-fun hit () Bool (= (bvand (bvlshr word shift) (_ bv1 64)) (_ bv1 64)))
(define-fun ref () Bool (= (bvand (bvlshr (concat high low) ((_ zero_extend 64) (residue x))) (_ bv1 128)) (_ bv1 128)))
(assert (bvsle lo hi))
(assert (bvult (bvsub hi lo) (_ bv128 64)))
; No two distinct admitted labels alias modulo 128.
(push) (assert (inside x)) (assert (inside y)) (assert (distinct x y)) (assert (= (residue x) (residue y))) (check-sat) (pop)
; Shift always representable, regardless of subject.
(push) (assert (bvuge shift (_ bv64 64))) (check-sat) (pop)
; Word selection and extraction agree with arbitrary 128-bit mask.
(push) (assert (distinct hit ref)) (check-sat) (pop)
; Single inserted label membership is exact; OR of such bits preserves membership.
(push) (assert (inside y)) (assert (distinct (= x y) (and (inside x) (= (residue x) (residue y))))) (check-sat) (pop)
; Negative witnesses: missing range check, wrong word, excessive shift.
(push) (assert (inside y)) (assert (not (inside x))) (assert (= (residue x) (residue y))) (check-sat) (pop)
(push) (assert (inside x)) (assert (= (bvand x (_ bv64 64)) (_ bv64 64))) (assert (distinct hit (= (bvand (bvlshr low shift) (_ bv1 64)) (_ bv1 64)))) (check-sat) (pop)
(push) (assert (inside x)) (assert (bvuge (residue x) (_ bv64 64))) (check-sat) (pop)
