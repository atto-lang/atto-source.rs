; MODEL_ONLY: two adjacent valid states and a single snapshot selection.
; Abstract sequential consistency under the lifecycle mutex, not a weak-memory proof.
(set-logic QF_LIA)
(declare-const cap Int)
(declare-const p0 Int)
(declare-const l0 Int)
(declare-const r0 Int)
(declare-const p1 Int)
(declare-const l1 Int)
(declare-const r1 Int)
(declare-const stop0 Bool)
(declare-const stop1 Bool)
(declare-const pick Bool)
(define-fun total ((p Int) (l Int) (r Int)) Int (+ p l r))
(define-fun valid ((p Int) (l Int) (r Int) (stopped Bool)) Bool
  (and (>= p 0) (>= l 0) (>= r 0) (<= (total p l r) cap)
       (=> stopped (= l 0))))
(assert (and (>= cap 0) (<= cap 9223372036854775807)
             (valid p0 l0 r0 stop0) (valid p1 l1 r1 stop1)))
(define-fun sp () Int (ite pick p1 p0))
(define-fun sl () Int (ite pick l1 l0))
(define-fun sr () Int (ite pick r1 r0))
(define-fun ss () Bool (ite pick stop1 stop0))
(define-fun charged () Int (total sp sl sr))
(define-fun retired () Bool (and ss (= charged 0)))
; Snapshot selects one complete valid state.
(push) (assert (not (valid sp sl sr ss))) (check-sat) (pop)
; No signed-i64 overflow in the nonnegative selected total.
(push) (assert (or (< charged 0) (> charged 9223372036854775807))) (check-sat) (pop)
; Closed admission does not imply physical retirement.
(push) (assert (and ss (> sr 0) retired)) (check-sat) (pop)
; Pending allocation also prevents physical retirement.
(push) (assert (and ss (> sp 0) retired)) (check-sat) (pop)
; A coherent snapshot matches exactly one of the two states.
(push) (assert (not (or (and (= sp p0) (= sl l0) (= sr r0) (= ss stop0))
                       (and (= sp p1) (= sl l1) (= sr r1) (= ss stop1))))) (check-sat) (pop)
; Negative control: live-to-retiring move preserves charge but mixed reads double count.
(push) (assert (and (not stop0) stop1 (= p0 0) (= p1 0) (= r0 0)
                    (= l0 cap) (> l0 0) (= r1 l0) (= l1 0)
                    (> (+ l0 r1) cap))) (check-sat) (pop)
; Negative control: the reverse torn read fabricates zero during STOP.
(push) (assert (and (not stop0) stop1 (= p0 0) (= p1 0) (= r0 0)
                    (> l0 0) (= r1 l0) (= l1 0) (= (+ l1 r0) 0))) (check-sat) (pop)
; Non-vacuity: stopped but still charged is possible.
(push) (assert (and ss (> sr 0) (not retired))) (check-sat) (pop)
