; Abstract Wasm i32 Boolean representation and lowering obligations.
; No compiler checker refinement or effect-order proof is claimed here.
(set-logic QF_BV)
(declare-const a (_ BitVec 32))
(declare-const b (_ BitVec 32))
(define-fun canonical ((x (_ BitVec 32))) Bool (or (= x #x00000000) (= x #x00000001)))
(define-fun truth ((x (_ BitVec 32))) Bool (distinct x #x00000000))
(define-fun bit ((x Bool)) (_ BitVec 32) (ite x #x00000001 #x00000000))
(push)
(assert (and (canonical a) (canonical b)))
; i32.and/or/xor preserve canonical representation and realize Boolean truth tables.
(push)(assert (distinct (bvand a b) (bit (and (truth a) (truth b)))))(check-sat)(pop)
(push)(assert (distinct (bvor a b) (bit (or (truth a) (truth b)))))(check-sat)(pop)
(push)(assert (distinct (bvxor a b) (bit (xor (truth a) (truth b)))))(check-sat)(pop)
; Typed conditional results equal the eager result for pure canonical values.
(push)(assert (distinct (ite (truth a) b #x00000000) (bvand a b)))(check-sat)(pop)
(push)(assert (distinct (ite (truth a) #x00000001 b) (bvor a b)))(check-sat)(pop)
; Closure is necessary for induction through nested folds.
(push)(assert (or (not (canonical (bvand a b))) (not (canonical (bvor a b))) (not (canonical (bvxor a b)))))(check-sat)(pop)
(pop)
; Negative controls: arbitrary nonzero i32 values are not canonical Boolean inputs.
(push)(assert (= a #x00000002))(assert (= b #x00000001))(assert (distinct (bvand a b) (bit (and (truth a) (truth b)))))(check-sat)(pop)
(push)(assert (= a #x00000002))(assert (= b #x00000001))(assert (distinct (bvxor a b) (bit (xor (truth a) (truth b)))))(check-sat)(pop)
