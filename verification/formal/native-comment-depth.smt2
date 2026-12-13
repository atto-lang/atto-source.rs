; Native scalar comment depth: inductive arithmetic abstraction of the 64 guard.
; Does not establish lexer recognition, source offsets, or parser refinement.
(set-logic QF_LIA)
(declare-const depth Int)
(declare-const action Int)
; 0 = unrelated input, 1 = opener, 2 = closer while inside comment.
(define-fun valid_depth () Bool (and (<= 0 depth) (<= depth 64)))
(define-fun valid_action () Bool (and (<= 0 action) (<= action 2)))
(define-fun admitted () Bool (or (not (= action 1)) (< depth 64)))
(define-fun next_depth () Int
  (ite (= action 1) (+ depth 1)
    (ite (and (= action 2) (> depth 0)) (- depth 1) depth)))
; Initial state lies in the invariant.
(push)
(assert (= depth 0))
(assert (not valid_depth))
(check-sat)
(pop)
; Every admitted transition preserves the invariant.
(push)
(assert valid_depth)
(assert valid_action)
(assert admitted)
(assert (or (< next_depth 0) (> next_depth 64)))
(check-sat)
(pop)
; The next opener at full capacity must be denied.
(push)
(assert (= depth 64))
(assert (= action 1))
(assert admitted)
(check-sat)
(pop)
; Negative control: removing the opener guard admits overflow.
(push)
(assert valid_depth)
(assert (= action 1))
(assert (> next_depth 64))
(check-sat)
(pop)
; Negative control: an unconditional decrement can underflow at depth zero.
(push)
(assert (= depth 0))
(assert (= action 2))
(assert (< (- depth 1) 0))
(check-sat)
(pop)
