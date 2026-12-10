; Abstract UTF-16 surrogate conversion for canonical declaration identities.
; Not a refinement proof of Java or JavaScript runtime implementations.
(set-logic QF_BV)
(declare-const x (_ BitVec 32))
(declare-const y (_ BitVec 32))
(declare-const hi (_ BitVec 16))
(declare-const lo (_ BitVec 16))
(define-fun supp ((u (_ BitVec 32))) Bool (and (bvuge u #x00010000) (bvule u #x0010ffff)))
(define-fun high ((u (_ BitVec 32))) (_ BitVec 16)
  (bvadd #xd800 ((_ extract 15 0) (bvlshr (bvsub u #x00010000) #x0000000a))))
(define-fun low ((u (_ BitVec 32))) (_ BitVec 16)
  (bvadd #xdc00 ((_ extract 15 0) (bvand (bvsub u #x00010000) #x000003ff))))
(define-fun pair ((h (_ BitVec 16)) (l (_ BitVec 16))) Bool
  (and (bvuge h #xd800) (bvule h #xdbff) (bvuge l #xdc00) (bvule l #xdfff)))
(define-fun decode ((h (_ BitVec 16)) (l (_ BitVec 16))) (_ BitVec 32)
  (bvadd #x00010000 (bvshl ((_ zero_extend 16) (bvsub h #xd800)) #x0000000a) ((_ zero_extend 16) (bvsub l #xdc00))))
; Nonvacuity.
(push) (assert (supp x)) (check-sat) (pop)
; Every supplementary scalar yields a legal ordered surrogate pair.
(push) (assert (supp x)) (assert (not (pair (high x) (low x)))) (check-sat) (pop)
; Left inverse over the entire supplementary range.
(push) (assert (supp x)) (assert (distinct (decode (high x) (low x)) x)) (check-sat) (pop)
; Legal pairs decode to the supplementary scalar interval.
(push) (assert (pair hi lo)) (assert (not (supp (decode hi lo)))) (check-sat) (pop)
; Right inverse over every legal surrogate pair.
(push) (assert (pair hi lo)) (assert (or (distinct (high (decode hi lo)) hi) (distinct (low (decode hi lo)) lo))) (check-sat) (pop)
; The conversion is injective.
(push) (assert (and (supp x) (supp y) (distinct x y))) (assert (= (high x) (high y))) (assert (= (low x) (low y))) (check-sat) (pop)
; No valid pair also satisfies the reversed order.
(push) (assert (pair hi lo)) (assert (pair lo hi)) (check-sat) (pop)
; Mutant: missing supplementary offset returns the wrong scalar.
(push) (assert (pair hi lo)) (assert (distinct (bvsub (decode hi lo) #x00010000) (decode hi lo))) (check-sat) (pop)
; Mutant: omitting low ten bits collapses distinct scalars.
(push) (assert (and (supp x) (supp y) (distinct x y))) (assert (= (high x) (high y))) (check-sat) (pop)
; Mutant: accepting arbitrary surrogate units in either order admits an invalid pair.
(push) (assert (= hi #xdc00)) (assert (= lo #xd800)) (assert (not (pair hi lo))) (check-sat) (pop)
