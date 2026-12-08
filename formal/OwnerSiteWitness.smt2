(set-logic QF_BV)
(declare-const source_site (_ BitVec 8))
(declare-const source_owner_slot (_ BitVec 8))
(declare-const typed_owner_slot (_ BitVec 8))
(declare-const reported_owner_slot (_ BitVec 8))
(declare-const source_projected Bool)
(declare-const reported_projected Bool)
(define-fun strict () Bool
 (and (= source_owner_slot typed_owner_slot)
      (= typed_owner_slot reported_owner_slot)
      (= source_projected reported_projected)))
; A matching declaration-slot mapping is assumed; no proof of extraction.
(push) (assert strict) (assert (distinct source_owner_slot reported_owner_slot)) (check-sat) (pop)
(push) (assert strict) (assert (distinct source_projected reported_projected)) (check-sat) (pop)
; Coordinated typed and reported owner substitution if source is ignored.
(push) (assert (= typed_owner_slot reported_owner_slot)) (assert (distinct source_owner_slot reported_owner_slot)) (check-sat) (pop)
; Projection mismatch if only the owner identity is compared.
(push) (assert (= source_owner_slot reported_owner_slot)) (assert (distinct source_projected reported_projected)) (check-sat) (pop)
