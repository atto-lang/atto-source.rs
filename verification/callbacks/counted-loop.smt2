; Run with z3. Expected: unsat unsat unsat unsat unsat sat sat.
; Inductive obligations for a unit-step loop on normal continuations.
; Assumes the checked body cannot write the counter. No claim about the
; parser, generated code, unwinding, concurrent callbacks or termination
; of individual calls. Integers represent mathematical counts.
(set-logic QF_LIA)
(declare-const start Int)
(declare-const end Int)
(declare-const k Int)
(define-fun trips () Int (ite (< start end) (- end start) 0))
(define-fun i () Int (+ start k))
(assert (and (<= 0 start 9223372036854775807)
             (<= 0 end 9223372036854775807)
             (<= 0 k trips 64)))
; The concrete condition agrees with the static iteration index.
(push)
(assert (distinct (< i end) (< k trips)))
(check-sat)
(pop)
; Even the final update cannot overflow the signed counter.
(push)
(assert (< k trips))
(assert (or (> (+ i 1) 9223372036854775807)
            (distinct (+ i 1) (+ start (+ k 1)))))
(check-sat)
(pop)
; Body summaries include only paths that continue the loop. This applies
; to each role and independently to the joint terminal-outcome counter.
(declare-const lo Int)
(declare-const hi Int)
(declare-const actual Int)
(declare-const dmin Int)
(declare-const dmax Int)
(declare-const delta Int)
(assert (and (<= 0 lo actual hi) (<= 0 dmin delta dmax)))
(push)
(assert (< k trips))
(assert (not (<= (+ lo dmin) (+ actual delta) (+ hi dmax))))
(check-sat)
(pop)
; A return inside the body has its own exit check before the next step.
(declare-const minimum Int)
(push)
(assert (>= (+ lo dmin) minimum))
(assert (< (+ actual delta) minimum))
(check-sat)
(pop)
; If a prerequisite is present on every live entry to this iteration,
; monotone success counts retain it on every continuing path.
(push)
(assert (> lo 0))
(assert (= (+ actual delta) 0))
(check-sat)
(pop)
; Mutant: starting each iteration with fresh permissions permits call #2.
(push)
(assert (and (= k 1) (< k trips) (= actual 1) (= delta 1)
             (<= delta 1) (> (+ actual delta) 1)))
(check-sat)
(pop)
; Mutant: counting a skipped body can falsely certify an @once return.
(push)
(assert (and (= trips 0) (= actual 0) (= delta 1)
             (= (+ actual delta) 1) (< actual 1)))
(check-sat)
(pop)
