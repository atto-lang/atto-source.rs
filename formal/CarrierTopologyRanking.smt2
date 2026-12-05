; Advisory carrier topology ranking arithmetic only.
; Proves group-local cyclic selection and global fallback are permutations
; over every bounded lane count 2..512, arbitrary nonempty/empty tier groups,
; and every signed-32-bit rotation. This is not a scheduler liveness proof.
(set-logic ALL)
(declare-const n Int)
(declare-const thief Int)
(declare-const rotation Int)
(declare-const s0 Int)
(declare-const s1 Int)
(declare-const s2 Int)
(declare-const s3 Int)
(declare-const s4 Int)
(declare-const r1 Int)
(declare-const r2 Int)
(assert (<= 2 n))
(assert (<= n 512))
(assert (<= 0 thief))
(assert (< thief n))
(assert (<= (- 2147483648) rotation))
(assert (<= rotation 2147483647))
(assert (<= 0 s0))
(assert (<= 0 s1))
(assert (<= 0 s2))
(assert (<= 0 s3))
(assert (<= 0 s4))
(assert (= (+ s0 s1 s2 s3 s4) (- n 1)))
(define-fun safe-size ((x Int)) Int (ite (> x 0) x 1))
(define-fun start ((r Int)) Int
 (ite (< r s0) 0
  (ite (< r (+ s0 s1)) s0
   (ite (< r (+ s0 s1 s2)) (+ s0 s1)
    (ite (< r (+ s0 s1 s2 s3)) (+ s0 s1 s2)
     (+ s0 s1 s2 s3))))))
(define-fun finish ((r Int)) Int
 (ite (< r s0) s0
  (ite (< r (+ s0 s1)) (+ s0 s1)
   (ite (< r (+ s0 s1 s2)) (+ s0 s1 s2)
    (ite (< r (+ s0 s1 s2 s3)) (+ s0 s1 s2 s3)
     (+ s0 s1 s2 s3 s4))))))
(define-fun group-start ((r Int)) Int
 (ite (< r s0) 0
  (ite (< r (+ s0 s1)) s0
   (ite (< r (+ s0 s1 s2)) (+ s0 s1)
    (ite (< r (+ s0 s1 s2 s3)) (+ s0 s1 s2)
     (+ s0 s1 s2 s3))))))
(define-fun group-size ((r Int)) Int
 (ite (< r s0) s0
  (ite (< r (+ s0 s1)) s1
   (ite (< r (+ s0 s1 s2)) s2
    (ite (< r (+ s0 s1 s2 s3)) s3 s4)))))
(define-fun local-position ((r Int)) Int
 (+ (group-start r)
    (mod (+ rotation (- r (group-start r))) (safe-size (group-size r)))))
(define-fun global-position ((r Int)) Int
 (let ((k (mod (+ rotation r) (- n 1))))
  (ite (>= k thief) (+ k 1) k)))
; Q1: tier-local result always remains within the selected flattened tier vector.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1))))
(assert (or (< (local-position r1) 0) (>= (local-position r1) (- n 1))))
(check-sat)
(pop)
; Q2: two distinct tier-local ranks cannot select the same peer position.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1)) (<= 0 r2) (< r2 (- n 1)) (distinct r1 r2)))
(assert (= (local-position r1) (local-position r2)))
(check-sat)
(pop)
; Q3: a tier-local result cannot cross its tier's half-open interval.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1))))
(assert (or (< (local-position r1) (start r1)) (>= (local-position r1) (finish r1))))
(check-sat)
(pop)
; Q4: global fallback result always selects a valid lane index.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1))))
(assert (or (< (global-position r1) 0) (>= (global-position r1) n)))
(check-sat)
(pop)
; Q5: two distinct global ranks cannot select the same peer index.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1)) (<= 0 r2) (< r2 (- n 1)) (distinct r1 r2)))
(assert (= (global-position r1) (global-position r2)))
(check-sat)
(pop)
; Q6: global fallback never selects the thief itself.
(push)
(assert (and (<= 0 r1) (< r1 (- n 1))))
(assert (= (global-position r1) thief))
(check-sat)
(pop)
; Q7: non-vacuity witness: two lanes, thief 1, min signed rotation selects lane 0.
(push)
(assert (= n 2))
(assert (= thief 1))
(assert (= rotation (- 2147483648)))
(assert (= r1 0))
(assert (= (global-position r1) 0))
(check-sat)
(pop)
