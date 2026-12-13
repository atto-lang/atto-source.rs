; Abstract fixed-capacity SoA i64 geometry; not implementation refinement.
(set-logic QF_LIA)
(declare-const cap Int)
(declare-const len Int)
(declare-const row Int)
(declare-const field Int)
(declare-const other Int)
(assert (and (<= 1 cap) (<= cap 43690) (<= 0 len) (<= len cap)))
(assert (and (<= 0 field) (< field 3) (<= 0 other) (< other 3)))
(define-fun start ((f Int)) Int (ite (= f 0) 0 (ite (= f 1) (* 8 cap) (* 16 cap))))
(define-fun cell ((f Int) (r Int)) Int (+ (start f) (* 8 r)))
(define-fun admitted () Bool (and (<= 0 row) (< row len)))
(define-fun next () Int (ite (< len cap) (+ len 1) len))
; Admitted cell lies inside initialized slice, with complete width.
(push)(assert admitted)(assert (or (< (cell field row) (start field)) (> (+ (cell field row) 8) (+ (start field) (* 8 len)))))(check-sat)(pop)
; Initialized slice fits in field's reserved capacity.
(push)(assert (> (+ (start field) (* 8 len)) (+ (start field) (* 8 cap))))(check-sat)(pop)
; Distinct field slices cannot overlap.
(push)(assert (< field other))(assert (> (+ (start field) (* 8 len)) (start other)))(check-sat)(pop)
; New cell is outside old prefix and becomes valid on append.
(push)(assert (< len cap))(assert (not (and (= (cell field len) (+ (start field) (* 8 len))) (< len next))))(check-sat)(pop)
; Capacity exhaustion preserves length.
(push)(assert (= len cap))(assert (not (= next len)))(check-sat)(pop)
; Mutants: capacity-based read exposes tail; length-based column base overlaps
; existing data when the initialized prefix is shorter than capacity.
(push)(assert (and (<= 0 row) (< row cap) (not admitted)))(check-sat)(pop)
(push)(assert (= field 1))(assert (< len cap))(assert (distinct (* 8 len) (start field)))(check-sat)(pop)
