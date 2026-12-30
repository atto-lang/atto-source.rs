; Abstract task ABI state/generation model for one genuine arena slot.
; No forged interior-pointer, concurrent scheduling or lowering proof.
(set-logic QF_BV)
(declare-const state (_ BitVec 3))
(declare-const gen (_ BitVec 32))
(declare-const handle (_ BitVec 32))
(define-fun LIVE () (_ BitVec 3) #b001)
(define-fun RUNNING () (_ BitVec 3) #b010)
(define-fun DONE () (_ BitVec 3) #b011)
(define-fun CLOSED () (_ BitVec 3) #b101)
(define-fun valid () Bool (and (distinct gen #x00000000) (= gen handle)))
(define-fun request-ok () Bool (and valid (= state LIVE)))
(define-fun resume-ok () Bool (and valid (= state LIVE)))
(define-fun result-ok () Bool (and valid (= state DONE)))
(define-fun close-ok () Bool (and valid (or (= state LIVE) (= state DONE))))
(define-fun next-state () (_ BitVec 3) (ite close-ok CLOSED state))
(define-fun reuse-ok () Bool (and (= state CLOSED) (distinct gen #xffffffff)))
(define-fun next-gen () (_ BitVec 32) (ite reuse-ok (bvadd gen #x00000001) gen))
(assert (or (= state LIVE) (= state RUNNING) (= state DONE) (= state CLOSED)))
(assert (distinct gen #x00000000))
; Invalid generation never authorizes any accessor.
(push) (assert (distinct gen handle)) (assert (or request-ok resume-ok result-ok close-ok)) (check-sat) (pop)
; CLOSED and DONE cannot expose request payload.
(push) (assert (or (= state CLOSED) (= state DONE) (= state RUNNING))) (assert request-ok) (check-sat) (pop)
; Close transitions are irrevocable for that generation, even before reuse.
(push) (assert close-ok) (assert (or (and valid (= next-state LIVE)) (and valid (= next-state DONE)))) (check-sat) (pop)
; A recycled slot cannot accept the old generation.
(push) (assert reuse-ok) (assert (= handle gen)) (assert (= handle next-gen)) (check-sat) (pop)
; Reuse cannot wrap generation to zero.
(push) (assert reuse-ok) (assert (= next-gen #x00000000)) (check-sat) (pop)
; An exhausted generation cannot be recycled.
(push) (assert (= gen #xffffffff)) (assert reuse-ok) (check-sat) (pop)
; Return value only from DONE, no resume after DONE.
(push) (assert (or (and result-ok (distinct state DONE)) (and (= state DONE) resume-ok))) (check-sat) (pop)
; Controls: original missing state check admits a closed same-generation handle.
(push) (assert (= state CLOSED)) (assert valid) (check-sat) (pop)
; Positive LIVE request and DONE result.
(push) (assert request-ok) (check-sat) (pop)
(push) (assert result-ok) (check-sat) (pop)
; Recycling near maximum is possible once, then exhausts.
(push) (assert reuse-ok) (assert (= gen #xfffffffe)) (assert (= next-gen #xffffffff)) (check-sat) (pop)
