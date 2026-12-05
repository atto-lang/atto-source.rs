; SMT-LIB template for the advisory carrier topology ranking arithmetic.
; The verifier substitutes @@PEER_COUNT@@ with m=1..511 and @@SUFFIX@@
; with a unique integer suffix. Fixed moduli keep each check in QF_LIA.
; A 512-lane planner has 1..511 peers for each thief.
(set-logic QF_LIA)
(declare-const rotation Int)
(declare-const r1 Int)
(declare-const r2 Int)
(declare-const thief Int)
(assert (<= (- 2147483648) rotation))
(assert (<= rotation 2147483647))
(define-fun wrapped-rank-@@SUFFIX@@ ((r Int)) Int (mod (+ rotation r) @@PEER_COUNT@@))
(define-fun tier-local-position-@@SUFFIX@@ ((r Int)) Int (wrapped-rank-@@SUFFIX@@ r))
(define-fun global-position-@@SUFFIX@@ ((r Int)) Int
 (let ((k (wrapped-rank-@@SUFFIX@@ r)))
  (ite (>= k thief) (+ k 1) k)))
