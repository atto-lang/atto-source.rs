; Abstract two-declaration call-admission model; not compiler refinement.
; Exclusive mutators are unary, fixed-arity, and have no default metadata.
; An ordinary declaration may admit an omitted trailing argument.
(set-logic QF_LIA)
(declare-const same-name Bool)
(declare-const ordinary-arity Int)
(declare-const omittable Bool)
(declare-const none-default Bool)
(declare-const omission-default Bool)
(declare-const supplied Int)
(declare-const exclusive-request Bool)
(assert (and (<= 1 ordinary-arity) (<= ordinary-arity 2)))
(assert (and (<= 0 supplied) (<= supplied 2)))
(assert (=> omission-default omittable))
(define-fun presence () Bool (or omittable none-default omission-default))
(define-fun direct-conflict () Bool (and same-name (= ordinary-arity 1)))
(define-fun family-conflict () Bool (and same-name presence))
(define-fun admitted () Bool (not (or direct-conflict family-conflict)))
(define-fun ordinary-call () Bool
  (and (not exclusive-request)
       (or (= supplied ordinary-arity)
           (and omittable (= supplied (- ordinary-arity 1))))))
(define-fun exclusive-call () Bool (and exclusive-request (= supplied 1)))
; A name/arity-keyed legacy dispatcher could incorrectly use authority.
(define-fun legacy-authority () Bool (and same-name (= supplied 1)))
; Actual exclusive selection requires explicit request and fixed arity.
(define-fun selected-authority () Bool (and admitted exclusive-call))
; No ordinary call can collide with exclusive legacy authority under admission.
(push)
(assert (and admitted ordinary-call legacy-authority))
(check-sat)
(pop)
; Omitted arguments never create exclusive selected authority.
(push)
(assert (and selected-authority (= supplied 0)))
(check-sat)
(pop)
; An ordinary call cannot acquire explicit exclusive authority.
(push)
(assert (and ordinary-call selected-authority))
(check-sat)
(pop)
; Independent names retain exclusive authority despite ordinary defaults.
(push)
(assert (and (not same-name) omittable exclusive-request (= supplied 1) (not selected-authority)))
(check-sat)
(pop)
; Mutation control: remove presence-family guard, expose arity-remap collision.
(push)
(assert (and (not direct-conflict) family-conflict ordinary-call legacy-authority))
(check-sat)
(pop)
; Mutation control: remove direct collision guard.
(push)
(assert (and (not family-conflict) direct-conflict ordinary-call legacy-authority))
(check-sat)
(pop)
; Positive control: independent names with default metadata are admitted.
(push)
(assert (and admitted (not same-name) omission-default exclusive-call))
(check-sat)
(pop)
; Positive control: same name, distinct fixed arities, no presence remap.
(push)
(assert (and admitted same-name (= ordinary-arity 2) (not presence) exclusive-call))
(check-sat)
(pop)
