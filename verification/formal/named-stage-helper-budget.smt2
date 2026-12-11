; Named stage helper allocation: arithmetic abstraction of parser's 64 helper cap.
; No claim of parser/token/lexer or emitted Wasm refinement.
(set-logic QF_LIA)
(declare-const count Int)
(declare-const old_id Int)
(define-fun admitted () Bool (and (<= 0 count) (< count 64)))
(define-fun next_count () Int (+ count 1))
; Every admitted append remains within the 64-helper budget.
(push)
(assert admitted)
(assert (> next_count 64))
(check-sat)
(pop)
; A fresh monotonic helper index cannot collide with any prior helper.
(push)
(assert admitted)
(assert (and (<= 0 old_id) (< old_id count)))
(assert (= old_id count))
(check-sat)
(pop)
; Full capacity rejects the next append.
(push)
(assert (= count 64))
(assert admitted)
(check-sat)
(pop)
; Negative control: remove the capacity guard.
(push)
(assert (= count 64))
(assert (> next_count 64))
(check-sat)
(pop)
; Negative control: a modulo-32 identifier allocator can collide.
(push)
(assert admitted)
(assert (and (<= 0 old_id) (< old_id count)))
(assert (= old_id (mod count 32)))
(check-sat)
(pop)
