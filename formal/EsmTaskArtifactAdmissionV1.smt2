(set-logic QF_LIA)
(declare-const old_len Int)
(declare-const new_len Int)
(declare-const old_deny Bool)
(declare-const task_main Bool)
(declare-const task_plan Bool)
(declare-const valid Bool)
(assert (and (>= old_len 0) (> new_len 0)))
(define-fun denied () Bool (or old_deny task_main task_plan (not valid)))
(define-fun published () Int (ite denied 0 new_len))
; Rejection always retires prior artifact.
(push) (assert denied) (assert (> published 0)) (check-sat) (pop)
; Either task marker alone prevents emission even with otherwise valid input.
(push) (assert (or task_main task_plan)) (assert (> published 0)) (check-sat) (pop)
; Synchronous success publishes only fresh result.
(push) (assert (not denied)) (assert (not (= published new_len))) (check-sat) (pop)
; Output length after rejection independent of previous length.
(push) (assert denied) (assert (> old_len 0)) (assert (not (= published 0))) (check-sat) (pop)
; Negative controls: stale artifact on rejection, omitted task markers.
(push) (assert denied) (assert (> old_len 0)) (assert (> (ite denied old_len new_len) 0)) (check-sat) (pop)
(push) (assert task_main) (assert (not task_plan)) (assert valid) (assert (not old_deny)) (assert (> (ite (or old_deny task_plan (not valid)) 0 new_len) 0)) (check-sat) (pop)
(push) (assert task_plan) (assert (not task_main)) (assert valid) (assert (not old_deny)) (assert (> (ite (or old_deny task_main (not valid)) 0 new_len) 0)) (check-sat) (pop)
