; Abstract two-order diagnostic cache contract. Identity implies equal input inventory.
(set-logic QF_UF)
(declare-const sameInventory Bool)
(declare-const sameOrder Bool)
(declare-const success Bool)
(declare-const priorFirstError Bool)
(declare-const nextFirstError Bool)
(assert (=> (and sameInventory sameOrder) (= priorFirstError nextFirstError)))
(define-fun hit () Bool (and sameInventory (or success sameOrder)))
; A diagnostic hit cannot change the first error.
(push)
(assert (and hit (not success) (distinct priorFirstError nextFirstError)))
(check-sat)
(pop)
; A hit cannot cross inventory identities.
(push)
(assert (and hit (not sameInventory)))
(check-sat)
(pop)
; Successful exact-inventory results may reuse across order changes.
(push)
(assert (and hit success (not sameOrder)))
(check-sat)
(pop)
; Negative control: omit diagnostic order check.
(push)
(assert (and sameInventory (not success) (not sameOrder) (distinct priorFirstError nextFirstError)))
(check-sat)
(pop)
