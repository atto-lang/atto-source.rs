; Mathematical Handle32 representation, not allocator lifetime or authorization.
(set-logic QF_BV)
(declare-const b (_ BitVec 32))
(declare-const g (_ BitVec 32))
(declare-const s (_ BitVec 32))
(declare-const v (_ BitVec 32))
(declare-const s2 (_ BitVec 32))
(declare-const v2 (_ BitVec 32))
(define-fun mask ((k (_ BitVec 32))) (_ BitVec 32) (bvsub (bvshl #x00000001 k) #x00000001))
(define-fun valid-profile () Bool (and (bvuge b #x00000001) (bvule b #x0000001e) (bvuge g #x00000002) (bvule g (bvsub #x00000020 b))))
(define-fun valid ((slot (_ BitVec 32)) (gen (_ BitVec 32))) Bool (and (bvugt slot #x00000000) (bvule slot (mask b)) (bvugt gen #x00000000) (bvule gen (mask g))))
(define-fun pack ((slot (_ BitVec 32)) (gen (_ BitVec 32))) (_ BitVec 32) (bvor (bvshl gen b) slot))
(assert valid-profile)
(assert (valid s v))
; Both fields survive packing, and null is impossible.
(push) (assert (not (= (bvand (pack s v) (mask b)) s))) (check-sat) (pop)
(push) (assert (not (= (bvlshr (pack s v) b) v))) (check-sat) (pop)
(push) (assert (= (pack s v) #x00000000)) (check-sat) (pop)
; Injective within one fixed profile.
(push) (assert (valid s2 v2)) (assert (or (not (= s s2)) (not (= v v2)))) (assert (= (pack s v) (pack s2 v2))) (check-sat) (pop)
; Internal live flag does not overlap generation bits (g <= 31).
(push) (assert (not (= (bvand v #x80000000) #x00000000))) (check-sat) (pop)
(push) (assert (not (= (bvand (bvor v #x80000000) #x7fffffff) v))) (check-sat) (pop)
; Controls: public words can use sign bit; arithmetic shift is wrong; masking off public sign bit is wrong.
(push) (assert (not (= (bvand (pack s v) #x80000000) #x00000000))) (check-sat) (pop)
(push) (assert (not (= (bvashr (pack s v) b) v))) (check-sat) (pop)
(push) (assert (not (= (bvand (pack s v) #x7fffffff) (pack s v)))) (check-sat) (pop)
