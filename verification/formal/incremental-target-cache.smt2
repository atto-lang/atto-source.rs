; Abstract cache identity and deterministic compiler observation.
; Assumes admitted inventory identities are collision-free, compilation is
; deterministic under the pinned profile, and cached bytes are authentic.
(set-logic ALL)
(declare-sort Inventory 0)
(declare-sort Entry 0)
(declare-sort Revision 0)
(declare-sort Observation 0)
(declare-datatypes () ((Target Posix Windows)))
(declare-datatypes () ((Key (key (revision Revision) (target Target) (entry Entry) (inventory Inventory)))))
(declare-const r1 Revision)
(declare-const r2 Revision)
(declare-const t1 Target)
(declare-const t2 Target)
(declare-const e1 Entry)
(declare-const e2 Entry)
(declare-const i1 Inventory)
(declare-const i2 Inventory)
(declare-fun compile (Revision Target Entry Inventory) Observation)
(define-fun hit () Bool (= (key r1 t1 e1 i1) (key r2 t2 e2 i2)))
(define-fun same-output () Bool (= (compile r1 t1 e1 i1) (compile r2 t2 e2 i2)))
(push)
(assert (and hit (not same-output)))
(check-sat) ; UNSAT: exact key cannot select a different observation
(pop)
(push)
(assert (and hit (distinct t1 t2)))
(check-sat) ; UNSAT: target isolation
(pop)
(push)
(assert (and hit (distinct i1 i2)))
(check-sat) ; UNSAT: edit isolation
(pop)
(push)
(assert (and hit (distinct e1 e2)))
(check-sat) ; UNSAT: entry isolation
(pop)
(push)
(assert (and hit (distinct r1 r2)))
(check-sat) ; UNSAT: revision isolation
(pop)
(push)
(assert (and hit same-output))
(check-sat) ; SAT: valid warm hit
(pop)
(push)
(assert (and (= r1 r2) (= e1 e2) (= i1 i2) (distinct t1 t2) (not same-output)))
(check-sat) ; SAT: mutant omitting target admits a stale observation
(pop)
(push)
(assert (and (= r1 r2) (= e1 e2) (= t1 t2) (distinct i1 i2) (not same-output)))
(check-sat) ; SAT: mutant omitting inventory admits a stale observation
(pop)
