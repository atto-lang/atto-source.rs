; HOST-ONLY arithmetic/refinement of the single sleeping scoped-task idle rule.
; n is virtual time, w wake time, d effective deadline, zero is unset.
; Scope: one unfinished sleeping task, positive checked relative deadlines;
; not a proof of task scheduling, frame materialization or cleanup execution.
(set-logic QF_LIA)
(declare-const n Int)
(declare-const w Int)
(declare-const d Int)
(declare-const outer Int)
(declare-const ms Int)
(define-fun cap () Int 9223372036854775807)
(define-fun valid () Bool (and (<= 0 n) (< n w) (<= w cap) (<= 0 d cap)))
(define-fun limit () Int (ite (and (not (= d 0)) (>= w d)) d 0))
(define-fun cancel () Bool (and (not (= limit 0)) (<= limit w)))
; Cancellation equals deadline-at-or-before-wake, including the tie.
(push)(assert valid)(assert (not (= cancel (and (> d 0) (<= d w)))))(check-sat)(pop)
; Strictly earlier wake never cancels.
(push)(assert valid)(assert (> d w))(assert cancel)(check-sat)(pop)
; Unset deadline never cancels.
(push)(assert valid)(assert (= d 0))(assert cancel)(check-sat)(pop)
; No wake at or after a live deadline is admitted.
(push)(assert valid)(assert (> d 0))(assert (>= w d))(assert (not cancel))(check-sat)(pop)
; Checked relative timeout addition is positive and in signed range.
(push)(assert (and (<= 0 n cap) (> ms 0) (<= ms (- cap n))))(assert (or (<= (+ n ms) 0) (> (+ n ms) cap)))(check-sat)(pop)
; Nested deadline min never extends either live deadline.
(define-fun inner () Int (+ n ms))
(define-fun effective () Int (ite (and (> outer 0) (< outer inner)) outer inner))
(push)(assert (and (<= 0 n cap) (> ms 0) (<= ms (- cap n)) (< 0 outer) (<= outer cap)))(assert (or (> effective outer) (> effective inner) (<= effective 0)))(check-sat)(pop)
; Old strict-wake rule misses tie.
(push)(assert valid)(assert (> d 0))(assert (= w d))(assert (not (> w d)))(check-sat)(pop)
; Without checked addition, overflow is reachable.
(push)(assert (and (<= 0 n cap) (> ms 0) (<= ms cap)))(assert (> (+ n ms) cap))(check-sat)(pop)
; Ignoring the outer deadline can extend an active scope.
(push)(assert (and (<= 0 n cap) (> ms 0) (<= ms (- cap n)) (< 0 outer inner)))(check-sat)(pop)
