; SMT proof of signed i64 safe-quotient admission, not compiler refinement.
(set-option :produce-models true)
(set-option :timeout 5000)
(set-logic QF_BV)
(define-fun min64 () (_ BitVec 64) #x8000000000000000)
(define-fun minus1 () (_ BitVec 64) #xffffffffffffffff)
(define-fun zero () (_ BitVec 64) #x0000000000000000)
(define-fun one () (_ BitVec 64) #x0000000000000001)
(declare-const n (_ BitVec 64))
(declare-const d (_ BitVec 64))
(define-fun fault ((x (_ BitVec 64)) (y (_ BitVec 64))) Bool
  (or (= y zero) (and (= x min64) (= y minus1))))
(define-fun safe-divisor ((y (_ BitVec 64))) Bool
  (and (distinct y zero) (distinct y minus1)))
; Universal safety: find ANY numerator and admitted divisor that fault.
(push)
(assert (safe-divisor d))
(assert (fault n d))
(check-sat) ; unsat
(pop)
; Completeness for unknown numerator: every rejected divisor has MIN as a witness.
(push)
(assert (not (safe-divisor d)))
(assert (not (fault min64 d)))
(check-sat) ; unsat
(pop)
; Constant folding may admit -1 with a proven non-MIN numerator.
(push)
(assert (= d minus1))
(assert (distinct n min64))
(assert (fault n d))
(check-sat) ; unsat
(pop)
; Identity divisor is exact for ALL bit patterns.
(push)
(assert (distinct (bvsdiv n one) n))
(check-sat) ; unsat
(pop)
; MIN divisor: quotient is exactly 1 for MIN, and 0 otherwise.
(push)
(assert (distinct (bvsdiv n min64) (ite (= n min64) one zero)))
(check-sat) ; unsat
(pop)
; Mutant that only excludes zero admits MIN/-1.
(push)
(assert (distinct d zero))
(assert (fault n d))
(check-sat) ; sat
(get-value (n d))
(pop)
; Mutant that only excludes -1 admits zero.
(push)
(assert (distinct d minus1))
(assert (fault n d))
(check-sat) ; sat
(get-value (d))
(pop)
; Mutant that treats division by -1 as always valid is false.
(push)
(assert (= d minus1))
(assert (fault n d))
(check-sat) ; sat
(get-value (n d))
(pop)
