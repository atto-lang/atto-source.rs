; Canonical Unicode scalar UTF-8 framing, independent mathematical codec model.
; Excludes C0 and DEL for DeclId fields. Not extracted from compiler code.
(set-logic QF_BV)
(define-fun scalar ((x (_ BitVec 32))) Bool
  (and (bvule x #x0010ffff) (or (bvult x #x0000d800) (bvugt x #x0000dfff))))
(define-fun allowed ((x (_ BitVec 32))) Bool
  (and (scalar x) (bvuge x #x00000020) (distinct x #x0000007f)))
(define-fun width ((x (_ BitVec 32))) (_ BitVec 3)
  (ite (bvule x #x0000007f) #b001
  (ite (bvule x #x000007ff) #b010
  (ite (bvule x #x0000ffff) #b011 #b100))))
(define-fun b0 ((x (_ BitVec 32))) (_ BitVec 8) ((_ extract 7 0) x))
(define-fun cont ((x (_ BitVec 32))) (_ BitVec 8) (bvor #x80 (bvand (b0 x) #x3f)))
(define-fun enc ((x (_ BitVec 32))) (_ BitVec 32)
  (ite (= (width x) #b001) (concat (b0 x) #x000000)
  (ite (= (width x) #b010) (concat (bvor #xc0 (b0 (bvlshr x #x00000006))) (cont x) #x0000)
  (ite (= (width x) #b011) (concat (bvor #xe0 (b0 (bvlshr x #x0000000c))) (cont (bvlshr x #x00000006)) (cont x) #x00)
  (concat (bvor #xf0 (b0 (bvlshr x #x00000012))) (cont (bvlshr x #x0000000c)) (cont (bvlshr x #x00000006)) (cont x))))))
(define-fun a ((p (_ BitVec 32))) (_ BitVec 8) ((_ extract 31 24) p))
(define-fun b ((p (_ BitVec 32))) (_ BitVec 8) ((_ extract 23 16) p))
(define-fun c ((p (_ BitVec 32))) (_ BitVec 8) ((_ extract 15 8) p))
(define-fun d ((p (_ BitVec 32))) (_ BitVec 8) ((_ extract 7 0) p))
(define-fun ext ((v (_ BitVec 8)) (mask (_ BitVec 8))) (_ BitVec 32) ((_ zero_extend 24) (bvand v mask)))
(define-fun continuation ((v (_ BitVec 8))) Bool (= (bvand v #xc0) #x80))
(define-fun dec ((w (_ BitVec 3)) (p (_ BitVec 32))) (_ BitVec 32)
 (ite (= w #b001) (ext (a p) #x7f)
 (ite (= w #b010) (bvor (bvshl (ext (a p) #x1f) #x00000006) (ext (b p) #x3f))
 (ite (= w #b011) (bvor (bvshl (ext (a p) #x0f) #x0000000c) (bvshl (ext (b p) #x3f) #x00000006) (ext (c p) #x3f))
 (bvor (bvshl (ext (a p) #x07) #x00000012) (bvshl (ext (b p) #x3f) #x0000000c) (bvshl (ext (c p) #x3f) #x00000006) (ext (d p) #x3f))))))
; Independent byte grammar, including shortest form and padding convention.
(define-fun shape ((w (_ BitVec 3)) (p (_ BitVec 32))) Bool
 (or (and (= w #b001) (bvule (a p) #x7f) (= ((_ extract 23 0) p) #x000000))
     (and (= w #b010) (bvuge (a p) #xc2) (bvule (a p) #xdf) (continuation (b p)) (= ((_ extract 15 0) p) #x0000))
     (and (= w #b011) (bvuge (a p) #xe0) (bvule (a p) #xef) (continuation (b p)) (continuation (c p)) (= (d p) #x00)
          (or (distinct (a p) #xe0) (bvuge (b p) #xa0))
          (or (distinct (a p) #xed) (bvult (b p) #xa0)))
     (and (= w #b100) (bvuge (a p) #xf0) (bvule (a p) #xf4) (continuation (b p)) (continuation (c p)) (continuation (d p))
          (or (distinct (a p) #xf0) (bvuge (b p) #x90))
          (or (distinct (a p) #xf4) (bvule (b p) #x8f)))))
(define-fun valid ((w (_ BitVec 3)) (p (_ BitVec 32))) Bool
 (and (shape w p) (not (and (= w #b001) (or (bvult (a p) #x20) (= (a p) #x7f))))))
(declare-const x (_ BitVec 32))
(declare-const y (_ BitVec 32))
(declare-const w (_ BitVec 3))
(declare-const p (_ BitVec 32))
; Nonvacuity.
(push) (assert (allowed x)) (check-sat) (pop)
; Encoder output accepted by independent grammar.
(push) (assert (allowed x)) (assert (not (valid (width x) (enc x)))) (check-sat) (pop)
; Left inverse.
(push) (assert (allowed x)) (assert (distinct (dec (width x) (enc x)) x)) (check-sat) (pop)
; Decoder never accepts prohibited scalar or control.
(push) (assert (valid w p)) (assert (not (allowed (dec w p)))) (check-sat) (pop)
; Decoder enforces shortest width.
(push) (assert (valid w p)) (assert (distinct w (width (dec w p)))) (check-sat) (pop)
; Right inverse for accepted byte grammar.
(push) (assert (valid w p)) (assert (distinct p (enc (dec w p)))) (check-sat) (pop)
; No distinct allowed scalars share a framed encoding.
(push) (assert (and (allowed x) (allowed y) (distinct x y))) (assert (= (width x) (width y))) (assert (= (enc x) (enc y))) (check-sat) (pop)
; Mutant controls: weak two-byte lead admits overlong ASCII.
(push) (assert (= w #b010)) (assert (= p #xc1a10000)) (assert (= (dec w p) #x00000061)) (assert (not (valid w p))) (check-sat) (pop)
; Weak three-byte grammar admits surrogate.
(push) (assert (= w #b011)) (assert (= p #xeda08000)) (assert (= (dec w p) #x0000d800)) (assert (not (valid w p))) (check-sat) (pop)
; Weak four-byte grammar admits a scalar above Unicode maximum.
(push) (assert (= w #b100)) (assert (= p #xf4908080)) (assert (= (dec w p) #x00110000)) (assert (not (valid w p))) (check-sat) (pop)
; Grammar without DeclId restriction admits DEL.
(push) (assert (= w #b001)) (assert (= p #x7f000000)) (assert (shape w p)) (assert (not (valid w p))) (check-sat) (pop)
