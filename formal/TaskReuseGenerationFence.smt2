; Selected closed task frame, sequential RT_NEW reuse reference.
; Assumes authenticated free-list head and a physically quiescent frame.
; Denial preserves list and frame state, not the observable panic_code.
(set-logic QF_BV)
(declare-const head (_ BitVec 32))
(declare-const next (_ BitVec 32))
(declare-const gen (_ BitVec 32))
(declare-const stale (_ BitVec 32))
(declare-const closed Bool)
(assert (distinct head #x00000000))
(assert (distinct head next))
(assert (distinct gen #x00000000))
(define-fun allowed () Bool (and closed (distinct gen #xffffffff)))
(define-fun new-head () (_ BitVec 32) (ite allowed next head))
(define-fun new-gen () (_ BitVec 32) (ite allowed (bvadd gen #x00000001) gen))
(define-fun new-closed () Bool (and closed (not allowed)))
(define-fun new-handle () (_ BitVec 64) (concat new-gen head))
; Denied transition leaves selected frame and list unchanged.
(push) (assert (not allowed)) (assert (or (distinct new-head head) (distinct new-gen gen) (distinct new-closed closed))) (check-sat) (pop)
; Last valid issuance is possible; no wrapping or zero generation.
(push) (assert allowed) (assert (or (bvule new-gen gen) (= new-gen #x00000000))) (check-sat) (pop)
; Previously issued handle for this offset cannot authenticate after reuse.
(push) (assert allowed) (assert (bvule stale gen)) (assert (= (concat stale head) new-handle)) (check-sat) (pop)
; Successful reuse consumes precisely the selected head and marks it live.
(push) (assert allowed) (assert (or (distinct new-head next) new-closed)) (check-sat) (pop)
; Exhaustion cannot unlink head, and nonclosed frame cannot be admitted.
(push) (assert (or (= gen #xffffffff) (not closed))) (assert allowed) (check-sat) (pop)
; Witness final nonzero generation.
(push) (assert closed) (assert (= gen #xfffffffe)) (assert allowed) (assert (= new-gen #xffffffff)) (check-sat) (pop)
; Mutation: early unlink corrupts list on rejected reuse.
(push) (assert closed) (assert (= gen #xffffffff)) (assert (not allowed)) (assert (distinct next new-head)) (check-sat) (pop)
; Mutation: wrapping max generation to one would reissue stale handle.
(push) (assert closed) (assert (= gen #xffffffff)) (assert (= stale #x00000001)) (assert (= (concat stale head) (concat #x00000001 head))) (check-sat) (pop)
