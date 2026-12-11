; MODEL ONLY: two-way branch, checked update, phi, checked post-join add.
; Assumes pure Boolean condition and exclusive predecessor selection.
; Observable publication is modeled as a single final commit; no general CFG,
; side-effect, loop, production lowering, or concurrency proof.
(set-logic QF_BV)
(declare-const cond Bool)
(declare-const a (_ BitVec 64))
(declare-const b (_ BitVec 64))
(declare-const c (_ BitVec 64))
(declare-const d (_ BitVec 64))
(declare-const prior (_ BitVec 64))
(define-fun wideadd ((x (_ BitVec 64)) (y (_ BitVec 64))) (_ BitVec 65)
  (bvadd ((_ sign_extend 1) x) ((_ sign_extend 1) y)))
(define-fun widesub ((x (_ BitVec 64)) (y (_ BitVec 64))) (_ BitVec 65)
  (bvsub ((_ sign_extend 1) x) ((_ sign_extend 1) y)))
(define-fun fits ((w (_ BitVec 65))) Bool (= w ((_ sign_extend 1) ((_ extract 63 0) w))))
(define-fun addfail ((x (_ BitVec 64)) (y (_ BitVec 64))) Bool
  (bvslt (bvand (bvxor x (bvadd x y)) (bvxor y (bvadd x y))) (_ bv0 64)))
(define-fun subfail ((x (_ BitVec 64)) (y (_ BitVec 64))) Bool
  (bvslt (bvand (bvxor x y) (bvxor x (bvsub x y))) (_ bv0 64)))
(define-fun chosen () (_ BitVec 65) (ite cond (wideadd a b) (widesub a c)))
(define-fun refphi () (_ BitVec 64) ((_ extract 63 0) chosen))
(define-fun reffail () Bool (or (not (fits chosen)) (not (fits (wideadd refphi d)))))
(define-fun refout () (_ BitVec 64) (ite reffail prior ((_ extract 63 0) (wideadd refphi d))))
(define-fun left () (_ BitVec 64) (bvadd a b))
(define-fun right () (_ BitVec 64) (bvsub a c))
(define-fun phi () (_ BitVec 64) (ite cond left right))
(define-fun branchfail () Bool (ite cond (addfail a b) (subfail a c)))
(define-fun fail () Bool (or branchfail (addfail phi d)))
(define-fun out () (_ BitVec 64) (ite fail prior (bvadd phi d)))
; 1-4: classification, result, selected predecessor, failure atomicity.
(push)(assert (distinct fail reffail))(check-sat)(pop)
(push)(assert (distinct out refout))(check-sat)(pop)
(push)(assert (distinct phi refphi))(check-sat)(pop)
(push)(assert fail)(assert (distinct out prior))(check-sat)(pop)
; 5-8: witnesses for wrong phi, eager untaken branch, dropped branch trap, early publication.
(push)(assert (not fail))(assert (distinct out (bvadd (ite cond right left) d)))(check-sat)(pop)
(push)(assert (not fail))(assert (ite cond (subfail a c) (addfail a b)))(check-sat)(pop)
(push)(assert branchfail)(assert (not (addfail phi d)))(check-sat)(pop)
(push)(assert (not branchfail))(assert (addfail phi d))(assert (distinct phi prior))(check-sat)(pop)
