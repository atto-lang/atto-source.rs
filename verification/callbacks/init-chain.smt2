; Induction over a synchronous @once chain with arbitrary helper depth.
; n counts preparation stages that have yet to succeed. Returning unwinds
; exactly depth result stages. A failure or cancellation freezes the trace.
; No liveness or scheduler assumptions. Callback start and success are distinct.
(set-logic QF_LIA)
(declare-const depth Int)
(declare-const n Int)
(declare-const pending Int)
(declare-const calls Int)
(declare-const phase Int)
(declare-const cancel Bool)
(declare-const ok Bool)
; 0 preparing, 1 in callback, 2 processing results, 3 normal exit.
(declare-const stopped Bool)
(define-fun inv ((p Int) (left Int) (post Int) (count Int)) Bool
 (and (<= 0 left) (<= left depth) (<= 0 post) (<= post depth)
      (or (and (= p 0) (= count 0) (= post depth))
          (and (= p 1) (= count 1) (= left 0) (= post depth))
          (and (= p 2) (= count 1) (= left 0))
          (and (= p 3) (= count 1) (= left 0) (= post 0)))))
(assert (>= depth 0))
(push)
(assert (not (inv 0 depth depth 0)))
(check-sat) ; unsat: base
(pop)
(assert (inv phase n pending calls))
(define-fun live () Bool (and (not stopped) (not cancel) (< phase 3)))
(define-fun start () Bool (and live (= phase 0) (= n 0)))
(define-fun done () Bool (and live (= phase 2) (= pending 0)))
(define-fun fail () Bool (and live (not start) (not done) (not ok)))
(define-fun advance () Bool (and live (not fail)))
(define-fun next-p () Int (ite (or start done (and advance (= phase 1))) (+ phase 1) phase))
(define-fun next-n () Int (ite (and advance (= phase 0) (> n 0)) (- n 1) n))
(define-fun next-post () Int (ite (and advance (= phase 2) (> pending 0)) (- pending 1) pending))
(define-fun next-count () Int (ite start (+ calls 1) calls))
(define-fun next-stop () Bool (or stopped cancel fail))
(push)
(assert (or (not (inv next-p next-n next-post next-count))
            (and start (> n 0))
            (and (or cancel stopped fail) (or (not next-stop) (distinct calls next-count)))
            (and (= next-p 3) (distinct next-count 1))))
(check-sat) ; unsat: induction and safety obligations
(pop)
; Nonvacuity and controls. Each must have a witness.
(push)
(assert (and start (> depth 1)))
(check-sat) ; sat
(pop)
(push)
(assert (and done (> depth 1)))
(check-sat) ; sat
(pop)
(push)
(assert (and live (= phase 0) (= n 1) (not (inv 1 n pending (+ calls 1)))))
(check-sat) ; sat: starting inside the final initializer
(pop)
(push)
(assert (and fail (= phase 2) (not (inv 1 n pending (+ calls 1)))))
(check-sat) ; sat: retry on postprocessing failure
(pop)
(push)
(assert (and cancel (= phase 0) (= n 0) (distinct (+ calls 1) next-count)))
(check-sat) ; sat: dispatch after cancellation
(pop)
