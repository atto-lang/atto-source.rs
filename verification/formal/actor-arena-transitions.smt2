; FixedActorArena single-step inductive model; count of all other live slots is k.
; Exclusive access, unique arena identity and well-formed pre-state assumed.
(set-logic QF_LIA)
(declare-const n Int)
(declare-const k Int)
(declare-const g Int)
(declare-const occupied Bool)
(declare-const ctor_ok Bool)
(declare-const handle_gen Int)
(define-fun maxgen () Int 18446744073709551615)
(define-fun count () Int (+ k (ite occupied 1 0)))
(define-fun admit () Bool (and (not occupied) (< g maxgen)))
(define-fun commit () Bool (and admit ctor_ok))
(define-fun valid_take () Bool (and occupied (= handle_gen g)))
(define-fun post_insert_count () Int (+ count (ite commit 1 0)))
(define-fun post_take_count () Int (- count (ite valid_take 1 0)))
(define-fun post_gen () Int (ite valid_take (ite (< g maxgen) (+ g 1) maxgen) g))
(assert (and (<= 1 n) (<= n 4096) (<= 0 k) (< k n) (<= 1 g) (<= g maxgen) (=> occupied (< g maxgen))))
(push)
(assert (or (< post_insert_count 0) (> post_insert_count n)))
(check-sat) ; unsat: insertion preserves capacity
(pop)
(push)
(assert (or (< post_take_count 0) (> post_take_count n)))
(check-sat) ; unsat: removal preserves capacity
(pop)
(push)
(assert (and (not ctor_ok) (distinct post_insert_count count)))
(check-sat) ; unsat: failed construction leaves occupancy unchanged
(pop)
(push)
(assert (and valid_take (<= post_gen g)))
(check-sat) ; unsat: successful take strictly advances generation
(pop)
(push)
(assert (and valid_take (= post_gen handle_gen)))
(check-sat) ; unsat: removed handle cannot validate against next generation
(pop)
(push)
(assert (and (= g maxgen) admit))
(check-sat) ; unsat: retired slot cannot be admitted
(pop)
(push)
(assert (and (= count n) admit))
(check-sat) ; unsat: full arena cannot invoke constructor for any chosen slot
(pop)
(push)
(assert (and (= g (- maxgen 1)) valid_take (distinct post_gen maxgen)))
(check-sat) ; unsat: exhaustion retires rather than wraps
(pop)
(push)
(assert commit)
(check-sat) ; sat: insertion possible
(pop)
(push)
(assert valid_take)
(check-sat) ; sat: removal possible
(pop)
(push)
(assert (and admit (not ctor_ok)))
(check-sat) ; sat: admitted constructor may fail
(pop)
