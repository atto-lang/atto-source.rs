; Abstract bounded reservation, including two physical-prefix indices.
(set-logic QF_BV)
(declare-const base (_ BitVec 32))
(declare-const ord (_ BitVec 32))
(declare-const other (_ BitVec 32))
(define-fun cap () (_ BitVec 32) #x000f4240)
(define-fun wide ((x (_ BitVec 32))) (_ BitVec 64)
  (bvadd ((_ zero_extend 32) base) ((_ zero_extend 32) x)))
(define-fun slot ((x (_ BitVec 32))) (_ BitVec 32) (bvadd base x))
(define-fun admitted ((x (_ BitVec 32))) Bool
  (and (bvult x cap) (bvuge (slot x) base) (bvule (slot x) #xfffffffd)))
; Admission matches mathematical nonwrapping reservation.
(push)
(assert (distinct (admitted ord) (and (bvult ord cap) (bvule (wide ord) #x00000000fffffffd))))
(check-sat)
(pop)
; Distinct admitted ordinals cannot alias.
(push)
(assert (and (admitted ord) (admitted other) (distinct ord other) (= (slot ord) (slot other))))
(check-sat)
(pop)
; Physical prefix addition remains representable.
(push)
(assert (and (admitted ord) (bvult (bvadd (slot ord) #x00000002) (slot ord))))
(check-sat)
(pop)
; Negative control: omitting the physical-prefix bound allows wrap.
(push)
(assert (and (bvult ord cap) (bvuge (slot ord) base) (bvult (bvadd (slot ord) #x00000002) (slot ord))))
(check-sat)
(pop)
