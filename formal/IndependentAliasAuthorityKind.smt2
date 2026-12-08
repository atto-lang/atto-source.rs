(set-logic QF_BV)
; Four-bit presence and mutability masks. Authority is meaningful only at live sites.
(declare-const source (_ BitVec 4))
(declare-const source_mut (_ BitVec 4))
(declare-const reported (_ BitVec 4))
(declare-const reported_mut (_ BitVec 4))
(declare-const typed (_ BitVec 4))
(define-fun wellformed () Bool
 (and (= (bvand source_mut source) source_mut)
      (= (bvand reported_mut reported) reported_mut)))
(define-fun strict () Bool
 (and wellformed (= source reported) (= reported typed) (= source_mut reported_mut)))
; Source shared cannot become mutable.
(push) (assert strict) (assert (distinct (bvand reported_mut (bvnot source_mut)) #x0)) (check-sat) (pop)
; Source mutable cannot become shared.
(push) (assert strict) (assert (distinct (bvand source_mut (bvnot reported_mut)) #x0)) (check-sat) (pop)
; Source or report may not omit an actual typed site.
(push) (assert strict) (assert (distinct (bvand typed (bvnot reported)) #x0)) (check-sat) (pop)
; Extra reported sites cannot pass.
(push) (assert strict) (assert (distinct (bvand reported (bvnot typed)) #x0)) (check-sat) (pop)
; Mutant: erase authority kind while retaining site equality.
(push) (assert wellformed) (assert (= source reported)) (assert (= reported typed)) (assert (distinct source_mut reported_mut)) (check-sat) (pop)
; Mutant: trust coordinated producer lists but ignore typed presence.
(push) (assert wellformed) (assert (= source reported)) (assert (= source_mut reported_mut)) (assert (distinct (bvand typed (bvnot reported)) #x0)) (check-sat) (pop)
