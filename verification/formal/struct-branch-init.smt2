; Abstract 64-slot definite initialization domain for constructor branches.
; Bits mean definitely initialized, not runtime value or physical layout.
; Branch summaries are assumed sound; no parser/compiler refinement claim.
(set-logic QF_BV)
(declare-const entry (_ BitVec 64))
(declare-const left (_ BitVec 64))
(declare-const right (_ BitVec 64))
(declare-const required (_ BitVec 64))
(declare-const writes (_ BitVec 64))
(define-fun zero () (_ BitVec 64) #x0000000000000000)
(define-fun subset ((a (_ BitVec 64)) (b (_ BitVec 64))) Bool (= (bvand a b) a))
(define-fun join () (_ BitVec 64) (bvand left right))
(assert (subset entry left))
(assert (subset entry right))
; A definite fact at join is true on both predecessors.
(push)
(assert (subset required join))
(assert (or (not (subset required left)) (not (subset required right))))
(check-sat)
(pop)
; Facts already initialized before the branch survive.
(push)
(assert (not (subset entry join)))
(check-sat)
(pop)
; An admitted fresh write adds every requested field.
(push)
(assert (= (bvand writes join) zero))
(assert (not (subset writes (bvor join writes))))
(check-sat)
(pop)
; A join-based definite-read gate excludes missing predecessor fields.
(push)
(assert (subset required join))
(assert (distinct (bvand required (bvnot left)) zero))
(check-sat)
(pop)
; Mutation: union admits fields missing on at least one predecessor.
(push)
(assert (subset required (bvor left right)))
(assert (not (subset required join)))
(check-sat)
(pop)
; Mutation: checking freshness against only the intersection permits
; a write that duplicates initialization on one predecessor.
(push)
(assert (= (bvand writes join) zero))
(assert (distinct (bvand writes (bvor left right)) zero))
(check-sat)
(pop)
; Correct freshness requires disjointness from the MAY-initialized union.
(push)
(assert (= (bvand writes (bvor left right)) zero))
(assert (or (distinct (bvand writes left) zero) (distinct (bvand writes right) zero)))
(check-sat)
(pop)
