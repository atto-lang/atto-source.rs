; z3 loop-invariant.smt2
; Expect five unsat, two sat. Abstract integer model only.
; One component of the callback vector (a role or the outcome sum).
; The high endpoint is either finite or top, independently of target width.
(set-logic QF_LIA)
(declare-const lo Int)
(declare-const hi Int)
(declare-const top Bool)
(declare-const backHi Int)
(declare-const backTop Bool)
(declare-const n Int)
(assert (and (<= 0 lo hi) (<= 0 backHi)))
(define-fun widened () Bool (or top backTop (> backHi hi)))
(define-fun inside ((x Int)) Bool (and (<= lo x) (or widened (<= x hi))))
; Zero iterations. Initial counts remain reachable after widening.
(push)
(assert (and (<= lo n) (or top (<= n hi)) (not (inside n))))
(check-sat)
(pop)
; Induction. Reanalysis certifies every live back edge lies in the head.
; Returning and trapping edges do not participate.
(declare-const nextLo Int)
(declare-const nextHi Int)
(declare-const nextTop Bool)
(push)
(assert (and (<= lo nextLo) (or widened (and (not nextTop) (<= nextHi hi)))))
(assert (and (<= nextLo n) (or nextTop (<= n nextHi))))
(assert (not (inside n)))
(check-sat)
(pop)
; A finite maximum needs a finite upper endpoint strictly below the cap.
(declare-const cap Int)
(push)
(assert (and (inside n) (not widened) (< hi cap) (> (+ n 1) cap)))
(check-sat)
(pop)
; A prerequisite must be present even on the skipped path.
(push)
(assert (and (inside n) (>= lo 1) (= n 0)))
(check-sat)
(pop)
; Repeated nested increments preserve a widened outer upper bound.
(declare-const delta Int)
(push)
(assert (and widened (inside n) (>= delta 0) (not (inside (+ n delta)))))
(check-sat)
(pop)
; Mutant: the first body execution alone is used to prove @once.
(push)
(assert (and (= lo 0) (= hi 0) (= backHi 1) (= cap 1) (= n 0)
             (<= backHi cap) (> (+ backHi 1) cap)))
(check-sat)
(pop)
; Mutant: a nonempty body's lower bound replaces the entry lower bound.
(push)
(assert (and (= lo 0) (= hi 0) (= n 0) (= nextLo 1) (inside n) (< n nextLo)))
(check-sat)
(pop)
