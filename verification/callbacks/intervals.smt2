; z3 verification/callbacks/intervals.smt2
; Expected: unsat unsat unsat unsat unsat sat sat
; One component of Policy::block on synchronous normal continuations.
; Instantiate for a parameter or the independent joint-outcome sum.
; A failed call has spent a start but never reaches this continuation.
; This proves abstract transfer rules, not parser, codegen or liveness.
(set-logic QF_LIA)
(declare-const left Bool)
(declare-const liveA Bool)
(declare-const liveB Bool)
(declare-const a Int)
(declare-const b Int)
(declare-const la Int)
(declare-const ha Int)
(declare-const lb Int)
(declare-const hb Int)
(assert (and (<= 0 la a ha) (<= 0 lb b hb)))
(assert (ite left liveA liveB))
(define-fun n () Int (ite left a b))
(define-fun lo () Int (ite liveA (ite liveB (ite (< la lb) la lb) la) lb))
(define-fun hi () Int (ite liveA (ite liveB (ite (> ha hb) ha hb) ha) hb))
; Returning arms have been checked at their own exits and are absent here.
(push)
(assert (or (< n lo) (> n hi)))
(check-sat)
(pop)
; A lower bound can certify an exit or an ordering prerequisite (required=1).
(declare-const required Int)
(push)
(assert (and (>= lo required) (< n required)))
(check-sat)
(pop)
; A start must fit even if the callee fails. The same check with bound=1
; prevents two terminal outcomes.
(declare-const bound Int)
(push)
(assert (and (< hi bound) (> (+ n 1) bound)))
(check-sat)
(pop)
; Direct and aliased calls resolve to the same slot. On normal return
; both ends of its interval increase by one.
(declare-const alias Bool)
(define-fun direct () Int (ite alias 0 1))
(define-fun indirect () Int (ite alias 1 0))
(define-fun next () Int (+ n direct indirect))
(push)
(assert (or (< next (+ lo 1)) (> next (+ hi 1))))
(check-sat)
(pop)
; At a successful joint-outcome exit exactly one member has returned.
(push)
(assert (and (= lo 1) (<= hi 1) (distinct n 1)))
(check-sat)
(pop)
; Mutant controls. Separate alias counters can both pass a limit of one.
(push)
(declare-const aliasCount Int)
(assert (and (= n 1) (= hi 1) alias (= aliasCount 0) (< aliasCount 1) (> next 1)))
(check-sat)
(pop)
; Joining prerequisites by maximum can certify a path with no prior call.
(push)
(assert (and liveA liveB (= a 0) (= lb 1) left (= n 0) (> lb la)))
(check-sat)
(pop)
