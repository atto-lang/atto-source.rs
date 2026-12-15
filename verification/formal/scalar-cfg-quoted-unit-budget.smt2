; Abstract byte accounting for a valid UTF-8 logical key, Rust compact JSON.
; Excludes controls and backslash by premise; double quote costs one extra byte.
(set-logic QF_LIA)
(declare-const raw Int)
(declare-const quotes Int)
(declare-const cap Int)
(declare-const rest Int)
(assert (and (>= raw 1) (<= 0 quotes) (<= quotes raw) (>= cap 2) (>= rest 0)))
(define-fun encoded () Int (+ raw quotes 2))
(define-fun preflight () Bool (and (<= raw (- cap 2)) (<= quotes (- cap 2 raw))))
(push) (assert (distinct preflight (<= encoded cap))) (check-sat) (pop)
(push) (assert (not preflight)) (assert (<= (+ encoded rest) cap)) (check-sat) (pop)
(push) (assert preflight) (assert (< (- cap 2 raw) 0)) (check-sat) (pop)
(push) (assert preflight) (assert (> (+ raw quotes) (- cap 2))) (check-sat) (pop)
; Old raw-only preflight misses quote expansion.
(push) (assert (<= (+ raw 2) cap)) (assert (> encoded cap)) (check-sat) (pop)
; Unit can fit although complete receipt cannot.
(push) (assert preflight) (assert (> (+ encoded rest) cap)) (check-sat) (pop)
