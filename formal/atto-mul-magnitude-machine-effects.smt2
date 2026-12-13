; Machine magnitude conversion and abstract ordered arithmetic effects.
; The quotient theorem is proved separately in atto-mul-threshold-integer-proof.smt2.
(set-logic QF_BV)
(set-option :timeout 5000)
(declare-const a (_ BitVec 64))
(declare-const b (_ BitVec 64))
(define-fun neg ((v (_ BitVec 64))) Bool (bvslt v #x0000000000000000))
(define-fun mag ((v (_ BitVec 64))) (_ BitVec 64) (ite (neg v) (bvneg v) v))
(define-fun wide-abs ((v (_ BitVec 64))) (_ BitVec 65) (ite (neg v) (bvneg ((_ sign_extend 1) v)) ((_ sign_extend 1) v)))
(define-fun limit () (_ BitVec 64) (ite (xor (neg a) (neg b)) #x8000000000000000 #x7fffffffffffffff))
(push)(assert (distinct ((_ zero_extend 1) (mag a)) (wide-abs a)))(check-sat)(pop)
(push)(assert (bvugt (mag a) #x8000000000000000))(check-sat)(pop)
(push)(assert (distinct (= (mag b) #x0000000000000000) (= b #x0000000000000000)))(check-sat)(pop)
(push)(assert (distinct (= limit #x8000000000000000) (xor (neg a) (neg b))))(check-sat)(pop)
; An unsigned magnitude handles MIN without signed negation or a signed overflow.
(push)(assert (= a #x8000000000000000))(assert (= (mag a) #x8000000000000000))(check-sat)(pop)
; Ordered two-operation status; a successful operation has status 0.
; First fault absorbs the second, and the final unused result is zero on success.
(declare-const f1 Bool)(declare-const f2 Bool)
(define-fun s1 () (_ BitVec 2) (ite f1 #b01 #b00))
(define-fun reached2 () Bool (= s1 #b00))
(define-fun final () (_ BitVec 2) (ite reached2 (ite f2 #b10 #b00) s1))
(push)(assert (distinct final (ite f1 #b01 (ite f2 #b10 #b00))))(check-sat)(pop)
(push)(assert f1)(assert (or reached2 (distinct final #b01)))(check-sat)(pop)
(push)(assert (not f1))(assert f2)(assert (or (not reached2) (distinct final #b10)))(check-sat)(pop)
(push)(assert (distinct (= final #b00) (and (not f1) (not f2))))(check-sat)(pop)
; Negative controls: DCE first check, DCE second check, reorder both.
(push)(assert (distinct final (ite f2 #b10 #b00)))(check-sat)(pop)
(push)(assert (distinct final s1))(check-sat)(pop)
(push)(assert (distinct final (ite f2 #b10 s1)))(check-sat)(pop)
