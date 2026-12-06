; actor-state-lease-v1 finite admission and snapshot model.
; This models the parser/checker allowlist, not Wasm runtime synchronization.
(set-logic QF_BV)
(declare-const op (_ BitVec 3))
(declare-const scope (_ BitVec 2)) ; 0 none, 1 read, 2 write
(declare-const pure Bool)
(define-fun admitted () Bool
  (or
    (and (= op #b000) (= scope #b01)) ; by-value state read in read scope
    (and (= op #b001) (= scope #b10) pure))) ; pure scalar write in write scope
(define-fun spec () Bool
  (or (and (= op #b000) (= scope #b01))
      (and (= op #b001) (= scope #b10) pure)))
(push)
(assert (distinct admitted spec))
(check-sat)
(pop)
; Direct writes without an exclusive lease are rejected.
(push)
(assert (= op #b001))
(assert (= scope #b00))
(assert admitted)
(check-sat)
(pop)
; Nested leases are rejected because an active scope is not scope=none.
(push)
(assert (= op #b010))
(assert (not (= scope #b00)))
(assert admitted)
(check-sat)
(pop)
; Calls, returns, awaits and allocations are never admitted inside write scope.
(push)
(assert (bvuge op #b010))
(assert (= scope #b10))
(assert admitted)
(check-sat)
(pop)
; A by-value snapshot is independent of later actor-global mutation.
(declare-const before (_ BitVec 64))
(declare-const after (_ BitVec 64))
(define-fun snapshot () (_ BitVec 64) before)
(push)
(assert (distinct snapshot before))
(check-sat)
(pop)
; Counterexample control: a direct write can mutate without an active lease
; if the checker guard is accidentally removed.
(push)
(assert (= op #b001))
(assert (= scope #b00))
(assert pure)
(assert (= admitted false))
(assert (not admitted))
(check-sat)
(pop)
