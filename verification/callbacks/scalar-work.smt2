; One @once forwarding step. Arbitrary checked stages, including failures.
; Trace codes: 1 preparation, 2 callback, 3 processing, 4 normal return.
; Check a sequential machine against the nested expression semantics.
(set-logic QF_LIA)
(declare-const prep-ok Bool)
(declare-const callback-ok Bool)
(declare-const post-ok Bool)
(define-fun entered () Bool prep-ok)
(define-fun returned () Bool (and entered callback-ok))
(define-fun finished () Bool (and returned post-ok))
(define-fun starts () Int (ite entered 1 0))
(define-fun stop () Int (ite finished 4 (ite returned 3 (ite entered 2 1))))
(define-fun nested () Int
  (ite prep-ok (ite callback-ok (ite post-ok 4 3) 2) 1))
(push)
(assert (or (distinct stop nested)
            (distinct starts (ite (= nested 1) 0 1))
            (and (= stop 4) (distinct starts 1))
            (> starts 1)))
(check-sat) ; unsat
(pop)
; Mutants must produce counterexamples.
(push)
(assert (distinct 1 starts)) ; eagerly invoke before preparation
(check-sat) ; sat
(pop)
(push)
(assert (> (+ starts (ite (= stop 3) 1 0)) 1)) ; retry on post failure
(check-sat) ; sat
(pop)
(push)
(assert (and returned (distinct nested 4))) ; omit checked processing
(check-sat) ; sat
(pop)
(push)
(assert (and entered post-ok (distinct nested 4))) ; discard callback for * 0
(check-sat) ; sat
(pop)
