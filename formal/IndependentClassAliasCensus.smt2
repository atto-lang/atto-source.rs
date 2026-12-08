(set-logic QF_BV)
(declare-const actual (_ BitVec 8))
(declare-const reported (_ BitVec 8))
(declare-const claimed (_ BitVec 8))
(define-fun strict () Bool (and (= actual reported) (= reported claimed)))
; No missing facts under exact independent census.
(push) (assert strict) (assert (distinct (bvand actual (bvnot reported)) #x00)) (check-sat) (pop)
; No extra facts under exact independent census.
(push) (assert strict) (assert (distinct (bvand reported (bvnot actual)) #x00)) (check-sat) (pop)
; Coordinated omission cannot pass.
(push) (assert strict) (assert (= reported claimed)) (assert (distinct actual reported)) (check-sat) (pop)
; Mutant: both producer lists agree while an actual fact is missing.
(push) (assert (= reported claimed)) (assert (distinct (bvand actual (bvnot reported)) #x00)) (check-sat) (pop)
; Mutant: check only subset of actual, not equality.
(push) (assert (= (bvand reported actual) reported)) (assert (distinct actual reported)) (check-sat) (pop)
