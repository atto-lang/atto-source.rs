; Abstract aggregate Unicode field-length contract, not runtime refinement.
; a,b,c,d are counts of permitted scalars encoded in 1,2,3,4 UTF-8 bytes.
(set-logic QF_LIA)
(declare-const a Int)
(declare-const b Int)
(declare-const c Int)
(declare-const d Int)
(declare-const limit Int)
(define-fun u16 () Int (+ a b c (* 2 d)))
(define-fun u8 () Int (+ a (* 2 b) (* 3 c) (* 4 d)))
(define-fun scalars () Int (+ a b c d))
(assert (and (<= 0 a) (<= 0 b) (<= 0 c) (<= 0 d)
             (or (= limit 512) (= limit 4096))))
; Nonvacuity: valid field at the inclusive boundary.
(push) (assert (= u8 limit)) (assert (> scalars 0)) (check-sat) (pop)
; UTF-16 preliminary bound is sound: no valid byte-bounded field is rejected.
(push) (assert (<= u8 limit)) (assert (> u16 limit)) (check-sat) (pop)
; Scalar-count bound is also a necessary prefilter.
(push) (assert (<= u8 limit)) (assert (> scalars limit)) (check-sat) (pop)
; UTF-8 expansion is no greater than three bytes per UTF-16 unit.
(push) (assert (> u8 (* 3 u16))) (check-sat) (pop)
; Nonempty scalar sequences always have nonempty byte and unit representations.
(push) (assert (> scalars 0)) (assert (or (= u8 0) (= u16 0))) (check-sat) (pop)
; Exact UTF-8 limit implies both preliminary unit and scalar checks.
(push) (assert (= u8 limit)) (assert (or (> u16 limit) (> scalars limit))) (check-sat) (pop)
; Controls: checking only UTF-16 units or scalar count accepts oversized bytes.
(push) (assert (> scalars 0)) (assert (<= u16 limit)) (assert (> u8 limit)) (check-sat) (pop)
(push) (assert (> scalars 0)) (assert (<= scalars limit)) (assert (> u8 limit)) (check-sat) (pop)
; Incorrectly counting a four-byte scalar as three bytes admits oversized fields.
(push) (assert (> d 0)) (assert (<= (- u8 d) limit)) (assert (> u8 limit)) (check-sat) (pop)
