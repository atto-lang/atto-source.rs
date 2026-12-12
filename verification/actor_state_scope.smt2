; actor-state-lease-v1: finite policy abstraction.
; This verifies the stated admission relation and mutation controls.
; It does not prove that Rust parser/checker code refines this model, nor
; does it model cross-thread synchronization or Wasm execution.

(set-logic QF_BV)
(set-option :produce-models true)

; Operation tags: 0=read, 1=write, 2=call, 3=return,
; 4=await/suspend, 5=allocate, 6=alias/binder escape.
(declare-const op (_ BitVec 3))
; Scope tags: 0=none, 1=critical-read, 2=critical-write.
(declare-const scope (_ BitVec 2))
(declare-const actor_owner Bool)
(declare-const actor_state_field Bool)
(declare-const pure_scalar Bool)
(declare-const nested_scope Bool)
(declare-const binder_escapes Bool)

; Checker-side abstract relation.
(define-fun checker_admits () Bool
  (and actor_owner
       actor_state_field
       (not nested_scope)
       (not binder_escapes)
       (or
         (and (= op #b000) (= scope #b01))
         (and (= op #b001) (= scope #b10) pure_scalar))))

; Independently stated policy: the owner and field must be authoritative,
; no active lease may be nested/leaked, and the selected operation/scope
; pair must be exactly one permitted read or pure scalar write.
(define-fun policy_allows () Bool
  (and (= actor_owner true)
       (= actor_state_field true)
       (= nested_scope false)
       (= binder_escapes false)
       (=> (= op #b000) (= scope #b01))
       (=> (= op #b001) (and (= scope #b10) pure_scalar))
       (=> (not (or (= op #b000) (= op #b001))) false)))

; Equivalence, checked in both directions.
(push)
(assert (and checker_admits (not policy_allows)))
(check-sat)
(pop)
(push)
(assert (and policy_allows (not checker_admits)))
(check-sat)
(pop)

; Unsafe candidate admissions must be impossible.
(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b001))
(assert (= scope #b00))
(assert pure_scalar)
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert (not actor_owner))
(assert actor_state_field)
(assert (= op #b000))
(assert (= scope #b01))
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert (not actor_state_field))
(assert (= op #b000))
(assert (= scope #b01))
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b001))
(assert (= scope #b01))
(assert pure_scalar)
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b001))
(assert (= scope #b10))
(assert (not pure_scalar))
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b100)) ; await/suspend
(assert (= scope #b10))
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b110)) ; alias or binder escape
(assert (= scope #b10))
(assert binder_escapes)
(assert checker_admits)
(check-sat)
(pop)

; Nested scope must be rejected explicitly (not just covered by the formula).
(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b000))
(assert (= scope #b01))
(assert nested_scope)
(assert checker_admits)
(check-sat)
(pop)

; Mutation controls: deliberately weakened implementations must admit a
; counterexample, proving the negative controls are not vacuous.
(define-fun mutant_direct_write () Bool
  (and actor_owner actor_state_field (= op #b001)
       (= scope #b00) pure_scalar))
(push)
(assert mutant_direct_write)
(check-sat)
(pop)

(define-fun mutant_escape () Bool
  (and actor_owner actor_state_field (= op #b110)
       (= scope #b10) binder_escapes))
(push)
(assert mutant_escape)
(check-sat)
(pop)

(define-fun mutant_nested_scope () Bool
  (and actor_owner actor_state_field (= op #b000)
       (= scope #b01) nested_scope))
(push)
(assert mutant_nested_scope)
(check-sat)
(pop)

; Positive controls: at least one legal read and one legal pure write exist.
(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b000))
(assert (= scope #b01))
(assert (not nested_scope))
(assert (not binder_escapes))
(assert checker_admits)
(check-sat)
(pop)

(push)
(assert actor_owner)
(assert actor_state_field)
(assert (= op #b001))
(assert (= scope #b10))
(assert pure_scalar)
(assert (not nested_scope))
(assert (not binder_escapes))
(assert checker_admits)
(check-sat)
(pop)
