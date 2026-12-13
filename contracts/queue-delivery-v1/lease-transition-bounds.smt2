; Abstract serialized queue lease state transitions, bounded signed-64 nonnegative domain.
; Run: z3 -smt2 lease-transition-bounds.smt2
; Each check must return its expected result; no compiler/runtime refinement is claimed.

(set-logic QF_LIA)
(define-fun M () Int 9223372036854775807)
(declare-const e Int)(declare-const d Int)(declare-const w Int)(declare-const s Bool)
(declare-const n Int)(declare-const t Int)(declare-const ttl Int)(declare-const p Int)(declare-const op Int)
(assert (and (<= 0 e M) (<= 0 d M) (<= 0 w M) (<= 0 n M) (<= 0 t M) (<= 0 ttl M) (<= 0 p M) (<= 0 op 2)))
(define-fun clock () Bool (>= n w))
(define-fun claim () Bool (and (= op 0) clock (not s) (>= n d) (> ttl 0) (<= ttl (- M n)) (< e M)))
(define-fun live () Bool (and clock (not s) (> t 0) (= t e) (< n d)))
(define-fun renew () Bool (and (= op 1) live (> p d)))
(define-fun complete () Bool (and (= op 2) live))
(define-fun ok () Bool (or claim renew complete))
(define-fun e2 () Int (ite claim (+ e 1) e))
(define-fun d2 () Int (ite claim (+ n ttl) (ite renew p d)))
(define-fun w2 () Int (ite ok n w))
(define-fun s2 () Bool (or s complete))

; claim before expiry: expected unsat
(push 1)
(assert (and claim (< n d)))
(check-sat)
(pop 1)
; claim at exhausted epoch: expected unsat
(push 1)
(assert (and claim (= e M)))
(check-sat)
(pop 1)
; deadline overflow: expected unsat
(push 1)
(assert (> d2 M))
(check-sat)
(pop 1)
; epoch overflow: expected unsat
(push 1)
(assert (> e2 M))
(check-sat)
(pop 1)
; rollback acceptance: expected unsat
(push 1)
(assert (and ok (< n w)))
(check-sat)
(pop 1)
; watermark decrease: expected unsat
(push 1)
(assert (< w2 w))
(check-sat)
(pop 1)
; rejected transition mutates: expected unsat
(push 1)
(assert (and (not ok) (or (not (= e e2)) (not (= d d2)) (not (= w w2)) (not (= s s2)))))
(check-sat)
(pop 1)
; completion at/after deadline: expected unsat
(push 1)
(assert (and complete (>= n d)))
(check-sat)
(pop 1)
; wrong or zero token: expected unsat
(push 1)
(assert (and (or renew complete) (or (= t 0) (not (= t e)))))
(check-sat)
(pop 1)
; settled delivery accepted: expected unsat
(push 1)
(assert (and s ok))
(check-sat)
(pop 1)
; renewal fails to extend: expected unsat
(push 1)
(assert (and renew (<= d2 d)))
(check-sat)
(pop 1)
; old epoch can match reclaimed epoch: expected unsat
(push 1)
(assert (and claim (= e e2)))
(check-sat)
(pop 1)
; claim does not create future deadline: expected unsat
(push 1)
(assert (and claim (<= d2 n)))
(check-sat)
(pop 1)
; completion not terminal: expected unsat
(push 1)
(assert (and complete (not s2)))
(check-sat)
(pop 1)
; valid claim at boundary: expected sat
(push 1)
(assert (and claim (= e 1) (= n d) (= ttl 1)))
(check-sat)
(pop 1)
; valid renewal: expected sat
(push 1)
(assert (and renew (= e 1) (= t 1)))
(check-sat)
(pop 1)
; valid completion: expected sat
(push 1)
(assert (and complete (= e 1) (= t 1)))
(check-sat)
(pop 1)
; deadline maximum accepted safely: expected sat
(push 1)
(assert (and claim (= d2 M)))
(check-sat)
(pop 1)
; mutant omit epoch ceiling: expected sat
(push 1)
(assert (and (= op 0) clock (not s) (>= n d) (> ttl 0) (<= ttl (- M n)) (= e M) (> (+ e 1) M)))
(check-sat)
(pop 1)
; mutant omit TTL overflow ceiling: expected sat
(push 1)
(assert (and (= op 0) clock (not s) (>= n d) (> ttl 0) (< e M) (> (+ n ttl) M)))
(check-sat)
(pop 1)
; mutant inclusive completion: expected sat
(push 1)
(assert (and (= op 2) clock (not s) (> t 0) (= t e) (= n d)))
(check-sat)
(pop 1)
; mutant omit epoch equality: expected sat
(push 1)
(assert (and (= op 2) clock (not s) (> t 0) (not (= t e)) (< n d)))
(check-sat)
(pop 1)
; mutant omit monotonic clock: expected sat
(push 1)
(assert (and (= op 2) (not s) (> t 0) (= t e) (< n d) (< n w)))
(check-sat)
(pop 1)
