; MODEL_ONLY: two atomic commit attempts against one versioned lease.
; Commit-time clock is authoritative. The version never wraps.
; No claim about actual synchronization, persistence or external effects.
(set-logic QF_LIA)
(define-fun M () Int 9223372036854775807)
(define-fun bounded ((x Int)) Bool (<= 0 x M))
(define-fun admit ((v Int)(e Int)(d Int)(w Int)(s Bool)(snap Int)(token Int)(now Int)) Bool
  (and (= snap v) (< v M) (not s) (> token 0) (= token e)
       (>= now w) (< now d)))
(declare-const v Int)(declare-const e Int)(declare-const d Int)(declare-const w Int)
(declare-const s Bool)(declare-const a Int)(declare-const b Int)
(declare-const ta Int)(declare-const tb Int)(declare-const na Int)(declare-const nb Int)
(assert (and (bounded v) (bounded e) (bounded d) (bounded w)
             (bounded a) (bounded b) (bounded ta) (bounded tb)
             (bounded na) (bounded nb)))
(define-fun first () Bool (admit v e d w s a ta na))
(define-fun v1 () Int (ite first (+ v 1) v))
(define-fun w1 () Int (ite first na w))
(define-fun s1 () Bool (or s first))
(define-fun second () Bool (admit v1 e d w1 s1 b tb nb))
(define-fun v2 () Int (ite second (+ v1 1) v1))
(define-fun w2 () Int (ite second nb w1))
(define-fun s2 () Bool (or s1 second))
; Safety: both contenders cannot complete. expected unsat
(push 1)
(assert (and first second))
(check-sat)
(pop 1)
; Same-snapshot loser cannot commit after winner. expected unsat
(push 1)
(assert (and first (= a b) (= b v1)))
(check-sat)
(pop 1)
; No version or watermark rollback or overflow. expected unsat
(push 1)
(assert (or (< v2 v) (> v2 M) (< w2 w)))
(check-sat)
(pop 1)
; Stale epoch or expired lease cannot complete. expected unsat
(push 1)
(assert (and second (or (not (= tb e)) (>= nb d))))
(check-sat)
(pop 1)
; Rejected operation preserves all modeled state. expected unsat
(push 1)
(assert (and (not second) (or (not (= v2 v1)) (not (= w2 w1)) (not (= s2 s1)))))
(check-sat)
(pop 1)
; A winner exists for valid competing snapshots. expected sat
(push 1)
(assert (and (= a b) first (not second)))
(check-sat)
(pop 1)
; Failed first attempt need not block a valid second. expected sat
(push 1)
(assert (and (not first) second))
(check-sat)
(pop 1)
; Version exhaustion denies an otherwise valid completion. expected sat
(push 1)
(assert (and (= v M) (= a v) (not s) (> ta 0) (= ta e) (>= na w) (< na d) (not first)))
(check-sat)
(pop 1)
; Mutant using stale snapshot settlement flag AND version permits a duplicate. expected sat
(push 1)
(assert (and first (admit v e d w s b tb nb)))
(check-sat)
(pop 1)
; Mutant using pre-commit time accepts completion at expiry. expected sat
(push 1)
(assert (and first (= nb d) (>= nb na)))
(check-sat)
(pop 1)
