; Mathematical model of signed remainder correction used by Integer.mod.
; Premise: checked nonzero signed 64-bit divisor and a valid signed
; remainder produced by the underlying machine instruction.
; No claim of parser/checker/emitter refinement or fault handling.
(set-logic QF_LIA)
(define-fun lo () Int (- 9223372036854775808))
(define-fun hi () Int 9223372036854775807)
(declare-const b Int)
(declare-const r Int)
(define-fun magnitude () Int (ite (< b 0) (- b) b))
(assert (and (<= lo b) (<= b hi) (distinct b 0)))
(assert (and (<= lo r) (<= r hi)
             (< (- magnitude) r) (< r magnitude)))
(define-fun corrected () Int (ite (< r 0) (ite (< b 0) (- r b) (+ r b)) r))
; Euclidean interval.
(push)
(assert (not (and (<= 0 corrected) (< corrected magnitude))))
(check-sat)
(pop)
; Signed 64-bit representability even when divisor = MIN.
(push)
(assert (not (and (<= lo corrected) (<= corrected hi))))
(check-sat)
(pop)
; Correction preserves residue class (difference zero or one signed divisor).
(push)
(assert (not (or (= corrected r) (= (- corrected r) b) (= (- corrected r) (- b)))))
(check-sat)
(pop)
; Exact MIN divisor boundary: correction never needs abs(MIN) as machine value.
(push)
(assert (= b lo))
(assert (< r 0))
(assert (not (and (= corrected (- r b)) (<= 0 corrected) (<= corrected hi))))
(check-sat)
(pop)
; Mutation: uncorrected negative remainder is not Euclidean.
(push)
(assert (< r 0))
(assert (not (and (<= 0 r) (< r magnitude))))
(check-sat)
(pop)
; Mutation: adding a negative divisor instead of subtracting it fails.
(push)
(assert (and (< b 0) (< r 0)))
(assert (< (+ r b) 0))
(check-sat)
(pop)
