; Checked scalar layout arithmetic (64-bit offsets and 32-bit extent).
(set-logic QF_BV)
(declare-const x (_ BitVec 64))
(declare-const y (_ BitVec 64))
(declare-const size (_ BitVec 64))
(define-fun addWide ((a (_ BitVec 64)) (b (_ BitVec 64))) (_ BitVec 65)
  (bvadd ((_ zero_extend 1) a) ((_ zero_extend 1) b)))
(define-fun validAdd ((a (_ BitVec 64)) (b (_ BitVec 64))) Bool
  (= ((_ extract 64 64) (addWide a b)) #b0))
(define-fun o () (_ BitVec 64) (bvadd x y))
(define-fun e () (_ BitVec 64) (bvadd o size))
(assert (and (validAdd x y) (validAdd o size) (bvugt size (_ bv0 64))
  (bvule e (_ bv4294967295 64))))
(push)
(assert (or (bvult o x) (bvult o y) (bvule e o)
  (bvugt o (_ bv4294967295 64))))
(check-sat) ; UNSAT: checked offset and end do not wrap or exceed 32-bit budget
(pop)
(check-sat) ; SAT control
(reset)
(set-logic QF_BV)
(declare-const x (_ BitVec 64))
(declare-const a (_ BitVec 64))
(define-fun mask () (_ BitVec 64) (bvsub a (_ bv1 64)))
(define-fun sum () (_ BitVec 64) (bvadd x mask))
(define-fun rounded () (_ BitVec 64) (bvand sum (bvnot mask)))
(assert (and (bvugt a (_ bv0 64)) (bvule a (_ bv4096 64))
  (= (bvand a mask) (_ bv0 64)) (bvuge sum x)))
(push)
(assert (or (bvult rounded x) (bvugt (bvsub rounded x) mask)
  (distinct (bvand rounded mask) (_ bv0 64))))
(check-sat) ; UNSAT: checked bitmask alignment is aligned, upward, minimally padded
(pop)
(check-sat) ; SAT control
