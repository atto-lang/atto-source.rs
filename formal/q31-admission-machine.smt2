; Q31 signed 64-bit input admission versus widened value specification.
; Models value predicates and conditional state updates, not C/compiler refinement.
(set-logic QF_BV)
(define-fun B () (_ BitVec 64) (_ bv2147483648 64))
(define-fun N () (_ BitVec 64) (_ bv65536 64))
(define-fun range-ok ((r (_ BitVec 64)) (n (_ BitVec 64))) Bool (and (bvule n N) (bvult r B)))
(define-fun hi ((n (_ BitVec 64))) (_ BitVec 64) (bvshl n (_ bv31 64)))
(define-fun lo ((n (_ BitVec 64))) (_ BitVec 64) (bvsub n (hi n)))
(define-fun valid ((h (_ BitVec 64)) (r (_ BitVec 64)) (n (_ BitVec 64))) Bool
 (and (range-ok r n) (bvsge h (lo n)) (bvsle h (hi n)) (or (bvslt h (hi n)) (= r (_ bv0 64)))))
(define-fun exact ((h (_ BitVec 64)) (r (_ BitVec 64))) (_ BitVec 96)
 (bvadd (bvshl ((_ sign_extend 32) h) (_ bv31 96)) ((_ zero_extend 32) r)))
(define-fun hi96 ((n (_ BitVec 64))) (_ BitVec 96) (bvshl ((_ zero_extend 32) n) (_ bv31 96)))
(define-fun lo96 ((n (_ BitVec 64))) (_ BitVec 96) (bvsub ((_ zero_extend 32) n) (hi96 n)))
(define-fun spec ((h (_ BitVec 64)) (r (_ BitVec 64)) (n (_ BitVec 64))) Bool
 (and (range-ok r n) (bvsge (exact h r) (bvshl (lo96 n) (_ bv31 96))) (bvsle (exact h r) (bvshl (hi96 n) (_ bv31 96)))))
(declare-const ah (_ BitVec 64))(declare-const ar (_ BitVec 64))(declare-const an (_ BitVec 64))
(declare-const bh (_ BitVec 64))(declare-const br (_ BitVec 64))(declare-const bn (_ BitVec 64))
(define-fun admit () Bool (and (valid ah ar an) (valid bh br bn) (bvule an (bvsub N bn))))
(define-fun admit-spec () Bool (and (spec ah ar an) (spec bh br bn) (bvule (bvadd ((_ zero_extend 1) an) ((_ zero_extend 1) bn)) (_ bv65536 65))))
(declare-const oldh (_ BitVec 64))(declare-const oldr (_ BitVec 64))(declare-const oldn (_ BitVec 64))
(define-fun sr () (_ BitVec 64) (bvadd ar br))
(define-fun c () (_ BitVec 64) (ite (bvuge sr B) (_ bv1 64) (_ bv0 64)))
(define-fun rh () (_ BitVec 64) (bvadd (bvadd ah bh) c))
(define-fun rr () (_ BitVec 64) (bvsub sr (bvshl c (_ bv31 64))))
(define-fun rn () (_ BitVec 64) (bvadd an bn))
(define-fun oh () (_ BitVec 64) (ite admit rh oldh))
(define-fun orr () (_ BitVec 64) (ite admit rr oldr))
(define-fun onn () (_ BitVec 64) (ite admit rn oldn))
; 1-2: full input equivalence, including arbitrary malformed limb bit patterns.
(push)(assert (distinct (valid ah ar an) (spec ah ar an)))(check-sat)(pop)
(push)(assert (distinct admit admit-spec))(check-sat)(pop)
; 3: count-derived bounds are exactly representable under the first guard.
(push)(assert (range-ok ar an))(assert (or (distinct ((_ sign_extend 32) (hi an)) (hi96 an)) (distinct ((_ sign_extend 32) (lo an)) (lo96 an))))(check-sat)(pop)
; 4: admitted count subtraction cannot wrap.
(push)(assert (valid bh br bn))(assert (distinct ((_ zero_extend 1) (bvsub N bn)) (bvsub (_ bv65536 65) ((_ zero_extend 1) bn))))(check-sat)(pop)
; 5: abstract rejection preserves arbitrary output state.
(push)(assert (not admit))(assert (or (distinct oh oldh) (distinct orr oldr) (distinct onn oldn)))(check-sat)(pop)
; 6-9: admission/denial reachability and two defective predicate controls.
(push)(assert admit)(check-sat)(pop)
(push)(assert (valid ah ar an))(assert (valid bh br bn))(assert (not admit))(check-sat)(pop)
(push)(assert (range-ok ar an))(assert (bvsge ah (lo an)))(assert (bvsle ah (hi an)))(assert (not (spec ah ar an)))(check-sat)(pop)
(push)(assert (not admit))(assert (distinct rr oldr))(check-sat)(pop)
