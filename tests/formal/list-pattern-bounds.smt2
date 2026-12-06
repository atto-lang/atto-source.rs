; Abstract arithmetic contract for restricted List<int> matching.
; Rust-to-Wasm candidate #415: 32 elements, 16 fixed atoms, 8-byte cells.
; This does not prove the compiler, allocator, or emitted Wasm refines the model.
(set-logic QF_LIA)
(declare-const n Int)
(declare-const m Int)
(declare-const start Int)
(declare-const offset Int)
(assert (and (<= 0 n) (<= n 32) (<= 0 m) (<= m 16)))
; Allocation includes exactly one length word.
(push)
(assert (or (< (* 8 (+ n 1)) 8) (> (* 8 (+ n 1)) 264)))
(check-sat)
(pop)
; Every candidate cell fits its own allocation and excludes the header.
(push)
(assert (and (<= 0 start) (<= (+ start m) n) (<= 0 offset) (< offset m)))
(assert (or (< (* 8 (+ start offset 1)) 8)
            (> (+ (* 8 (+ start offset 1)) 8) (* 8 (+ n 1)))))
(check-sat)
(pop)
; Distinct ordered cells cannot overlap.
(push)
(declare-const other Int)
(assert (and (<= 0 start) (<= (+ start m) n) (<= 0 offset) (< offset other) (< other m)))
(assert (> (+ (* 8 (+ start offset 1)) 8) (* 8 (+ start other 1))))
(check-sat)
(pop)
; Nonempty fixed pattern, both ends unanchored: at most 32 starts.
(push)
(assert (and (<= 1 m) (<= m n)))
(assert (or (< (+ (- n m) 1) 1) (> (+ (- n m) 1) 32)))
(check-sat)
(pop)
; Boundary witness: the last cell of a full-size list ends at byte 264.
(push)
(assert (and (= n 32) (= m 1) (= start 31) (= offset 0)))
(assert (= (+ (* 8 (+ start offset 1)) 8) 264))
(check-sat)
(pop)
; A lone rest must collapse to one witness: the generic count would be 33.
(push)
(assert (and (= n 32) (= m 0)))
(assert (> (+ (- n m) 1) 32))
(check-sat)
(pop)
