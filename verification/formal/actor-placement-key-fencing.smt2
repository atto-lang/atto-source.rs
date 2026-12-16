; Placement key authentication: symbolic storage and object generations.
; Identity tuple is assumed unique and stable for the lifetime of an arena.
; This models validation and monotone transitions, not implementation refinement.
(set-logic QF_LIA)
(declare-const actor Int)
(declare-const incarnation Int)
(declare-const arena Int)
(declare-const slot Int)
(declare-const ka Int)
(declare-const ki Int)
(declare-const kr Int)
(declare-const ks Int)
(declare-const sg Int)
(declare-const og Int)
(declare-const ksg Int)
(declare-const kog Int)
(declare-const phase Int)
(declare-const sg2 Int)
(declare-const og2 Int)
(declare-const phase2 Int)
(define-fun maxgen () Int 18446744073709551615)
(define-fun identity () Bool (and (= actor ka) (= incarnation ki) (= arena kr) (= slot ks)))
(define-fun storage ((s Int) (p Int)) Bool (and identity (= ksg s) (distinct p 0)))
(define-fun object ((s Int) (o Int) (p Int)) Bool (and (storage s p) (= p 3) (= kog o)))
(assert (and (<= 1 actor) (<= 1 incarnation) (<= 1 arena) (<= 0 slot) (< slot 4096)
  (<= 1 sg) (<= sg maxgen) (<= 0 og) (<= og maxgen)
  (<= sg sg2) (<= sg2 maxgen) (<= og og2) (<= og2 maxgen)
  (<= 0 phase) (<= phase 3) (<= 0 phase2) (<= phase2 3)))
; A foreign identity cannot authorize either type of key.
(push) (assert (and (not identity) (or (storage sg phase) (object sg og phase)))) (check-sat) (pop)
; A stale storage generation remains stale under monotone storage generations.
(push) (assert (and (< ksg sg) (storage sg2 phase2))) (check-sat) (pop)
; A stale object generation remains stale under monotone object generations.
(push) (assert (and (< kog og) (object sg2 og2 phase2))) (check-sat) (pop)
; Destroy changes phase to reserved: a previously live key is denied immediately.
(push) (assert (and (object sg og 3) (= phase2 1) (object sg og phase2))) (check-sat) (pop)
; Republish in the same storage changes object generation: old key cannot read.
(push) (assert (and (object sg og 3) (< og maxgen) (= og2 (+ og 1)) (object sg og2 3))) (check-sat) (pop)
; Free and reserve changes storage generation: old key cannot read or free.
(push) (assert (and (storage sg 1) (< sg maxgen) (= sg2 (+ sg 1)) (or (storage sg2 1) (object sg2 og2 3)))) (check-sat) (pop)
; Positive control: correct live key is admissible.
(push) (assert (object sg og 3)) (check-sat) (pop)
; Negative control: dropping identity checks accepts a foreign matching key.
(push) (assert (and (not identity) (= sg ksg) (= og kog))) (check-sat) (pop)
; Negative control: storage-only validation accepts an older object after publish.
(push) (assert (and (object sg og 3) (< og maxgen) (= og2 (+ og 1)) (storage sg 3) (not (object sg og2 3)))) (check-sat) (pop)
; Negative control: resetting storage generation could resurrect an old key.
(push) (assert (and (storage sg 1) (< sg maxgen) (= sg2 (+ sg 1)) (storage sg 1) (not (storage sg2 1)))) (check-sat) (pop)
