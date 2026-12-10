; Arithmetic reference only; no compiler implementation refinement claim.
(set-logic QF_BV)
(declare-const a (_ BitVec 64))
(declare-const b (_ BitVec 64))
(define-fun sign ((x (_ BitVec 64))) (_ BitVec 1) ((_ extract 63 63) x))
(define-fun add64 () (_ BitVec 64) (bvadd a b))
(define-fun sub64 () (_ BitVec 64) (bvsub a b))
(define-fun add65 () (_ BitVec 65) (bvadd ((_ sign_extend 1) a) ((_ sign_extend 1) b)))
(define-fun sub65 () (_ BitVec 65) (bvsub ((_ sign_extend 1) a) ((_ sign_extend 1) b)))
(define-fun add-overflow () Bool (and (= (sign a) (sign b)) (distinct (sign a) (sign add64))))
(define-fun sub-overflow () Bool (and (distinct (sign a) (sign b)) (distinct (sign a) (sign sub64))))
(push)
(assert (distinct add-overflow (distinct add65 ((_ sign_extend 1) add64))))
(check-sat) ; unsat
(pop)
(push)
(assert (distinct sub-overflow (distinct sub65 ((_ sign_extend 1) sub64))))
(check-sat) ; unsat
(pop)
(push)
(assert (distinct (= a #x8000000000000000) (distinct (bvneg ((_ sign_extend 1) a)) ((_ sign_extend 1) (bvneg a)))))
(check-sat) ; unsat
(pop)
; Reduced-width multiplication check; deliberately not a 64-bit multiplication proof.
(declare-const x (_ BitVec 8))
(declare-const y (_ BitVec 8))
(define-fun mul16 () (_ BitVec 16) (bvmul ((_ sign_extend 8) x) ((_ sign_extend 8) y)))
(define-fun mul8 () (_ BitVec 8) (bvmul x y))
(push)
(assert (distinct (or (bvslt mul16 #xff80) (bvsgt mul16 #x007f)) (distinct mul16 ((_ sign_extend 8) mul8))))
(check-sat) ; unsat
(pop)
; Mutants: wrapping is not always equivalent to the wide result.
(push)
(assert (= a #x7fffffffffffffff))
(assert (= b #x0000000000000001))
(assert (distinct add65 ((_ sign_extend 1) add64)))
(check-sat) ; sat
(pop)
(push)
(assert (= a #x8000000000000000))
(assert (= b #x0000000000000001))
(assert sub-overflow)
(check-sat) ; sat
(pop)
(push)
(assert (= x #x7f))
(assert (= y #x02))
(assert (distinct mul16 ((_ sign_extend 8) mul8)))
(check-sat) ; sat
(pop)
