; Bounded scalar Array<int> dispatch reference model (not emitter proof).
(set-logic QF_AUFBV)
(declare-const n (_ BitVec 64))
(declare-const i (_ BitVec 64))
(declare-const v (_ BitVec 64))
(declare-const old (Array (_ BitVec 32) (_ BitVec 64)))
(declare-const probe (_ BitVec 32))
(assert (bvule n (_ bv32 64)))
(define-fun admitted () Bool (and (bvsge i (_ bv0 64)) (bvslt i n)))
(define-fun chosen () (_ BitVec 32) (ite (and (= i (_ bv0 64)) (bvult (_ bv0 64) n)) (_ bv8 32) (ite (and (= i (_ bv1 64)) (bvult (_ bv1 64) n)) (_ bv16 32) (ite (and (= i (_ bv2 64)) (bvult (_ bv2 64) n)) (_ bv24 32) (ite (and (= i (_ bv3 64)) (bvult (_ bv3 64) n)) (_ bv32 32) (ite (and (= i (_ bv4 64)) (bvult (_ bv4 64) n)) (_ bv40 32) (ite (and (= i (_ bv5 64)) (bvult (_ bv5 64) n)) (_ bv48 32) (ite (and (= i (_ bv6 64)) (bvult (_ bv6 64) n)) (_ bv56 32) (ite (and (= i (_ bv7 64)) (bvult (_ bv7 64) n)) (_ bv64 32) (ite (and (= i (_ bv8 64)) (bvult (_ bv8 64) n)) (_ bv72 32) (ite (and (= i (_ bv9 64)) (bvult (_ bv9 64) n)) (_ bv80 32) (ite (and (= i (_ bv10 64)) (bvult (_ bv10 64) n)) (_ bv88 32) (ite (and (= i (_ bv11 64)) (bvult (_ bv11 64) n)) (_ bv96 32) (ite (and (= i (_ bv12 64)) (bvult (_ bv12 64) n)) (_ bv104 32) (ite (and (= i (_ bv13 64)) (bvult (_ bv13 64) n)) (_ bv112 32) (ite (and (= i (_ bv14 64)) (bvult (_ bv14 64) n)) (_ bv120 32) (ite (and (= i (_ bv15 64)) (bvult (_ bv15 64) n)) (_ bv128 32) (ite (and (= i (_ bv16 64)) (bvult (_ bv16 64) n)) (_ bv136 32) (ite (and (= i (_ bv17 64)) (bvult (_ bv17 64) n)) (_ bv144 32) (ite (and (= i (_ bv18 64)) (bvult (_ bv18 64) n)) (_ bv152 32) (ite (and (= i (_ bv19 64)) (bvult (_ bv19 64) n)) (_ bv160 32) (ite (and (= i (_ bv20 64)) (bvult (_ bv20 64) n)) (_ bv168 32) (ite (and (= i (_ bv21 64)) (bvult (_ bv21 64) n)) (_ bv176 32) (ite (and (= i (_ bv22 64)) (bvult (_ bv22 64) n)) (_ bv184 32) (ite (and (= i (_ bv23 64)) (bvult (_ bv23 64) n)) (_ bv192 32) (ite (and (= i (_ bv24 64)) (bvult (_ bv24 64) n)) (_ bv200 32) (ite (and (= i (_ bv25 64)) (bvult (_ bv25 64) n)) (_ bv208 32) (ite (and (= i (_ bv26 64)) (bvult (_ bv26 64) n)) (_ bv216 32) (ite (and (= i (_ bv27 64)) (bvult (_ bv27 64) n)) (_ bv224 32) (ite (and (= i (_ bv28 64)) (bvult (_ bv28 64) n)) (_ bv232 32) (ite (and (= i (_ bv29 64)) (bvult (_ bv29 64) n)) (_ bv240 32) (ite (and (= i (_ bv30 64)) (bvult (_ bv30 64) n)) (_ bv248 32) (ite (and (= i (_ bv31 64)) (bvult (_ bv31 64) n)) (_ bv256 32) (_ bv0 32))))))))))))))))))))))))))))))))))
(define-fun taken () Bool (distinct chosen (_ bv0 32)))
(define-fun expected () (_ BitVec 32) (bvmul (bvadd ((_ extract 31 0) i) (_ bv1 32)) (_ bv8 32)))
(define-fun next () (Array (_ BitVec 32) (_ BitVec 64)) (ite taken (store old chosen v) old))
; Admission equivalence, exact offset, footprint, no mutation on rejection,
; admitted readback, frame for every other cell, preserved header.
(push) (assert (distinct taken admitted)) (check-sat) (pop)
(push) (assert (and taken (distinct chosen expected))) (check-sat) (pop)
(push) (assert (and taken (or (bvult chosen (_ bv8 32)) (bvugt (bvadd chosen (_ bv8 32)) (bvmul (bvadd ((_ extract 31 0) n) (_ bv1 32)) (_ bv8 32))) (distinct (bvand chosen (_ bv7 32)) (_ bv0 32))))) (check-sat) (pop)
(push) (assert (and (not admitted) (distinct next old))) (check-sat) (pop)
(push) (assert (and admitted (distinct (select next expected) v))) (check-sat) (pop)
(push) (assert (and (distinct probe chosen) (distinct (select next probe) (select old probe)))) (check-sat) (pop)
(push) (assert (distinct (select next (_ bv0 32)) (select old (_ bv0 32)))) (check-sat) (pop)
; Non-vacuity: accepted mutation, rejected wrap alias under a narrowing mutant,
; rejected negative under a negative-normalization mutant.
(push) (assert (and admitted (distinct next old))) (check-sat) (pop)
(push) (assert (= n (_ bv3 64))) (assert (= i (_ bv4294967296 64))) (assert (and (not admitted) (bvult ((_ extract 31 0) i) ((_ extract 31 0) n)))) (check-sat) (pop)
(push) (assert (= n (_ bv3 64))) (assert (= i (_ bv18446744073709551615 64))) (assert (and (not admitted) (bvult (bvadd i n) n))) (check-sat) (pop)
