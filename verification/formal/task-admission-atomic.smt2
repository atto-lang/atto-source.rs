; MODEL_ONLY: single serialized free-list head and wake admission transition.
; Assumes well-formed nonzero generation, nonempty free list, trusted memory.
; Not compiler translation validation, concurrency, host callback quiescence or cleanup.
(set-logic QF_BV)
(set-option :timeout 10000)
(declare-const head (_ BitVec 32))
(declare-const tail (_ BitVec 32))
(declare-const gen (_ BitVec 32))
(declare-const closed Bool)
(declare-const args-ok Bool)
(declare-const epoch (_ BitVec 32))
(declare-const ticket (_ BitVec 32))
(declare-const live Bool)
(define-fun zero () (_ BitVec 32) #x00000000)
(define-fun one () (_ BitVec 32) #x00000001)
(define-fun maxgen () (_ BitVec 32) #xffffffff)
(define-fun maxepoch () (_ BitVec 32) #x7fffffff)
(assert (and (distinct head zero) (distinct head tail) (distinct gen zero)))
(define-fun admit () Bool (and args-ok closed (distinct gen maxgen)))
(define-fun head-after () (_ BitVec 32) (ite admit tail head))
(define-fun gen-after () (_ BitVec 32) (ite admit (bvadd gen one) gen))
(define-fun wake () Bool (and live (= epoch ticket) (bvsge ticket zero) (distinct ticket maxepoch)))
(define-fun epoch-after () (_ BitVec 32) (ite wake (bvadd epoch one) epoch))
; Failure atomicity: either denial leaves the head and generation unchanged.
(push) (assert (not admit)) (assert (or (distinct head-after head) (distinct gen-after gen))) (check-sat) (pop)
; Failed argument evaluation cannot allocate a child.
(push) (assert (not args-ok)) (assert admit) (check-sat) (pop)
; Successful reuse increments without wrapping; it unlinks exactly one head.
(push) (assert admit) (assert (or (= gen-after zero) (= gen-after gen) (distinct head-after tail))) (check-sat) (pop)
; A rejected wake does not spend a ticket.
(push) (assert (not wake)) (assert (distinct epoch-after epoch)) (check-sat) (pop)
; A successful wake rejects replay of exactly that ticket at the next epoch.
(push) (assert wake) (assert (= epoch-after ticket)) (check-sat) (pop)
; Feasibility controls.
(push) (assert admit) (check-sat) (pop)
(push) (assert wake) (check-sat) (pop)
; Mutant: unlink before the generation check.
(push) (assert args-ok) (assert closed) (assert (= gen maxgen)) (assert (not admit)) (assert (distinct tail head)) (check-sat) (pop)
; Mutant: allocate before evaluating a trapping argument.
(push) (assert (not args-ok)) (assert closed) (assert (distinct gen maxgen)) (check-sat) (pop)
; Mutant: accept a same-generation duplicate after advancing the epoch.
(push) (assert wake) (assert (distinct epoch-after ticket)) (check-sat) (pop)
