; Source-free inductive summary invariants for Boolean reductions.
; Counts model a finite already evaluated prefix of well-typed Boolean values.
; No compiler refinement, allocation, or effectful array materialization proof.
(set-logic QF_LIA)
(declare-const n Int)
(declare-const t Int)
(declare-const x Bool)
(declare-const a Bool)
(declare-const o Bool)
(declare-const parity Bool)
(assert (and (<= 0 t) (<= t n)))
(assert (= a (= t n)))
(assert (= o (> t 0)))
(assert (= parity (= (mod t 2) 1)))
(define-fun n2 () Int (+ n 1))
(define-fun t2 () Int (+ t (ite x 1 0)))
; Empty identities.
(push)(assert (= n 0))(assert (or (not a) o parity))(check-sat)(pop)
; Count range preserved by a one-element extension.
(push)(assert (or (< t2 0) (> t2 n2)))(check-sat)(pop)
; Inductive conjunction summary.
(push)(assert (distinct (and a x) (= t2 n2)))(check-sat)(pop)
; Inductive disjunction summary.
(push)(assert (distinct (or o x) (> t2 0)))(check-sat)(pop)
; Inductive XOR parity summary.
(push)(assert (distinct (xor parity x) (= (mod t2 2) 1)))(check-sat)(pop)
; A decisive conjunction/disjunction cannot change value by adding another bool.
(push)(assert (or (and (not a) (and a x)) (and o (not (or o x)))))(check-sat)(pop)
; Negative control: exactly one true is not odd parity.
(push)(assert (= n 3))(assert (= t 3))(assert (distinct (= t 1) parity))(check-sat)(pop)
; Negative control: at least one true is not odd parity.
(push)(assert (= n 2))(assert (= t 2))(assert (distinct o parity))(check-sat)(pop)
