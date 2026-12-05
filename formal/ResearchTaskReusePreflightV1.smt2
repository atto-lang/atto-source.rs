; Abstract two-frame reuse of a nonempty, well-formed free list in RT_NEW.
; Actual Wasm emitter execution and arbitrary memory corruption are out of scope.
(set-logic QF_BV)
(declare-const head (_ BitVec 2))
(declare-const next1 (_ BitVec 2))
(declare-const next2 (_ BitVec 2))
(declare-const gen1 (_ BitVec 32))
(declare-const gen2 (_ BitVec 32))
(declare-const closed1 Bool)
(declare-const closed2 Bool)
(declare-const payload1 (_ BitVec 64))
(declare-const payload2 (_ BitVec 64))
(define-fun zero () (_ BitVec 2) #b00)
(define-fun first () Bool (= head #b01))
(define-fun tail () (_ BitVec 2) (ite first next1 next2))
(define-fun generation () (_ BitVec 32) (ite first gen1 gen2))
(define-fun closed () Bool (ite first closed1 closed2))
(define-fun allow () Bool (and closed (distinct generation #xffffffff)))
; Nonempty list containing one or two distinct frames, with terminal links.
(assert (or (= head #b01) (= head #b10)))
(assert (ite first
  (and (or (= next1 zero) (= next1 #b10)) (= next2 zero))
  (and (or (= next2 zero) (= next2 #b01)) (= next1 zero))))
(assert (=> (distinct tail zero) (ite first closed2 closed1)))
(assert (and (distinct gen1 #x00000000) (distinct gen2 #x00000000)))
(define-fun h2 () (_ BitVec 2) (ite allow tail head))
(define-fun n1 () (_ BitVec 2) (ite (and allow first) zero next1))
(define-fun n2 () (_ BitVec 2) (ite (and allow (not first)) zero next2))
(define-fun g1 () (_ BitVec 32) (ite (and allow first) (bvadd gen1 #x00000001) gen1))
(define-fun g2 () (_ BitVec 32) (ite (and allow (not first)) (bvadd gen2 #x00000001) gen2))
(define-fun c1 () Bool (and closed1 (not (and allow first))))
(define-fun c2 () Bool (and closed2 (not (and allow (not first)))))
(define-fun v1 () (_ BitVec 64) (ite (and allow first) #x0000000000000000 payload1))
(define-fun v2 () (_ BitVec 64) (ite (and allow (not first)) #x0000000000000000 payload2))
; 1 Denied reuse leaves modeled metadata and payload unchanged.
(push)
(assert (not allow))
(assert (or (distinct h2 head) (distinct n1 next1) (distinct n2 next2)
 (distinct g1 gen1) (distinct g2 gen2) (distinct c1 closed1)
 (distinct c2 closed2) (distinct v1 payload1) (distinct v2 payload2)))
(check-sat)
(pop)
; 2 Accepted reuse pops only the head; 3 generation is strictly increasing.
(push) (assert allow) (assert (distinct h2 tail)) (check-sat) (pop)
(push) (assert allow) (assert (not (bvugt (ite first g1 g2) generation))) (check-sat) (pop)
; 4 The selected frame is live, detached and scrubbed.
(push) (assert allow)
(assert (or (ite first c1 c2) (distinct (ite first n1 n2) zero)
 (distinct (ite first v1 v2) #x0000000000000000))) (check-sat) (pop)
; 5 The unselected frame is unchanged, including its generation and payload.
(push)
(assert (ite first (or (distinct n2 next2) (distinct g2 gen2) (distinct c2 closed2) (distinct v2 payload2))
 (or (distinct n1 next1) (distinct g1 gen1) (distinct c1 closed1) (distinct v1 payload1))))
(check-sat) (pop)
; 6 A valid nonempty remaining free list contains only the other closed frame.
(push) (assert allow) (assert (distinct h2 zero))
(assert (or (= h2 head) (not (ite first c2 c1)) (distinct (ite first n2 n1) zero))) (check-sat) (pop)
; 7 Old generation differs from the new one, 8 no accepted generation becomes zero.
(push) (assert allow) (assert (= (ite first g1 g2) generation)) (check-sat) (pop)
(push) (assert allow) (assert (= (ite first g1 g2) #x00000000)) (check-sat) (pop)
; Mutation A: pop before preflight loses a frame on exhaustion.
(push) (assert closed) (assert (= generation #xffffffff))
(assert (distinct tail head)) (check-sat) (pop)
; Mutation B: unchecked wrapping increment yields generation zero.
(push) (assert closed) (assert (= generation #xffffffff))
(assert (= (bvadd generation #x00000001) #x00000000)) (check-sat) (pop)
; Feasibility controls: maximum-minus-one reuse, and a genuine two-frame list.
(push) (assert allow) (assert (= generation #xfffffffe)) (assert (= (ite first g1 g2) #xffffffff)) (check-sat) (pop)
(push) (assert allow) (assert (distinct tail zero)) (check-sat) (pop)
