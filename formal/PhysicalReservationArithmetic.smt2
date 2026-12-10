; Abstract arithmetic refinement of physical_reservation_ledger_v1.rs.
; No implementation/concurrency/reclamation or receipt-authentication proof.
(set-logic QF_BV)
(declare-const cap (_ BitVec 64))
(declare-const used (_ BitVec 64))
(declare-const charge (_ BitVec 64))
(declare-const gen (_ BitVec 64))
(define-fun zero () (_ BitVec 64) #x0000000000000000)
(define-fun one () (_ BitVec 64) #x0000000000000001)
(define-fun max () (_ BitVec 64) #xffffffffffffffff)
(define-fun reserve-ok () Bool (and (bvule used cap) (bvugt charge zero) (bvule charge (bvsub cap used))))
(define-fun reclaim-ok () Bool (and (bvule used cap) (bvugt charge zero) (bvule charge used) (bvult gen max)))
; Successful reserve cannot wrap or exceed capacity.
(push) (assert reserve-ok) (assert (bvult (bvadd used charge) used)) (check-sat) (pop)
(push) (assert reserve-ok) (assert (bvugt (bvadd used charge) cap)) (check-sat) (pop)
; Reclaim cannot underflow or exceed capacity.
(push) (assert reclaim-ok) (assert (bvugt (bvsub used charge) used)) (check-sat) (pop)
(push) (assert reclaim-ok) (assert (bvugt (bvsub used charge) cap)) (check-sat) (pop)
; Advancing a live generation cannot wrap or retain the old identity.
(push) (assert reclaim-ok) (assert (bvule (bvadd gen one) gen)) (check-sat) (pop)
; Reserve followed by exact reclaim restores the counter.
(push) (assert reserve-ok) (assert (not (= (bvsub (bvadd used charge) charge) used))) (check-sat) (pop)
; A rejected over-capacity charge cannot be admitted by a non-wrapping addition.
(push) (assert (bvule used cap)) (assert (bvugt charge (bvsub cap used))) (assert (bvuge (bvadd used charge) used)) (assert (bvule (bvadd used charge) cap)) (check-sat) (pop)
; SAT controls: unchecked addition can wrap; unchecked reclaim can underflow;
; unchecked generation increment can wrap; exact-full capacity is reachable.
(push) (assert (bvult (bvadd used charge) used)) (check-sat) (pop)
(push) (assert (bvugt (bvsub used charge) used)) (check-sat) (pop)
(push) (assert (= (bvadd gen one) zero)) (check-sat) (pop)
(push) (assert reserve-ok) (assert (= (bvadd used charge) cap)) (check-sat) (pop)
