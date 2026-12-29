; Abstract mathematical model of monotone opposing arenas.
; Geometry: 16 pages of 65536 bytes; 40-byte header + 64 eight-byte slots.
; Assumes serialized, sound allocator transitions. No emitter refinement,
; arbitrary host memory modification, or scheduling guarantee is claimed.
(set-logic QF_LIA)
(define-fun end () Int 1048576)
(define-fun stride () Int 552)
(declare-const up Int)
(declare-const down Int)
(declare-const n Int)
(declare-const bytes Int)
(assert (and (<= 0 up) (<= up down) (<= down end)))
(assert (and (<= 0 n) (= down (- end (* stride n)))))
(assert (<= 0 bytes))
; Admitted upward growth preserves interval separation.
(push)
(assert (<= bytes (- down up)))
(assert (not (and (<= up (+ up bytes)) (<= (+ up bytes) down))))
(check-sat)
(pop)
; Admitted downward growth preserves separation and exact stride.
(push)
(assert (<= stride (- down up)))
(assert (not (and (<= up (- down stride)) (= (- down stride) (- end (* stride (+ n 1)))))))
(check-sat)
(pop)
; A successful sequential pair of allocations cannot overlap.
(push)
(assert (<= bytes (- down up)))
(assert (<= stride (- down (+ up bytes))))
(assert (> (+ up bytes) (- down stride)))
(check-sat)
(pop)
; A denied growth transition leaves the abstract state unchanged.
(push)
(assert (> bytes (- down up)))
(define-fun next-up () Int (ite (<= bytes (- down up)) (+ up bytes) up))
(assert (distinct next-up up))
(check-sat)
(pop)
; Mutation control: removing the room premise invalidates the invariant.
(push)
(assert (> (+ up bytes) down))
(check-sat)
(pop)
(push)
(assert (< (- down stride) up))
(check-sat)
(pop)
