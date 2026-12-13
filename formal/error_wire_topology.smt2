; Three-node abstract graph, independent of production compiler refinement.
(set-logic QF_BV)
; Each column is the incoming predecessor bitset for one node.
(declare-const c0 (_ BitVec 3))
(declare-const c1 (_ BitVec 3))
(declare-const c2 (_ BitVec 3))
(define-fun edge ((col (_ BitVec 3)) (bit (_ BitVec 3))) Bool
  (distinct (bvand col bit) #b000))
; Simultaneously remove zero-indegree vertices in the remaining subgraph.
(define-fun prune ((r (_ BitVec 3))) (_ BitVec 3)
  (bvand r (bvor (ite (edge c0 r) #b001 #b000)
                 (bvor (ite (edge c1 r) #b010 #b000)
                       (ite (edge c2 r) #b100 #b000)))))
(define-fun r1 () (_ BitVec 3) (prune #b111))
(define-fun r2 () (_ BitVec 3) (prune r1))
(define-fun r3 () (_ BitVec 3) (prune r2))
; Independent enumeration of all possible simple cycles on three vertices.
(define-fun cyclic () Bool
  (or (edge c0 #b001) (edge c1 #b010) (edge c2 #b100)
      (and (edge c1 #b001) (edge c0 #b010))
      (and (edge c2 #b001) (edge c0 #b100))
      (and (edge c2 #b010) (edge c1 #b100))
      (and (edge c1 #b001) (edge c2 #b010) (edge c0 #b100))
      (and (edge c2 #b001) (edge c1 #b100) (edge c0 #b010))))
; A cycle cannot pass the removal test.
(push)
(assert cyclic)
(assert (= r3 #b000))
(check-sat)
(pop)
; An acyclic graph must be exhausted.
(push)
(assert (not cyclic))
(assert (distinct r3 #b000))
(check-sat)
(pop)
; After three rounds, the remainder is a fixed point.
(push)
(assert (distinct (prune r3) r3))
(check-sat)
(pop)
; Positive control: a nonempty acyclic graph passes.
(push)
(assert (= c0 #b000))
(assert (= c1 #b001))
(assert (= c2 #b010))
(assert (= r3 #b000))
(check-sat)
(pop)
; Negative control: a cycle survives.
(push)
(assert (= c0 #b100))
(assert (= c1 #b001))
(assert (= c2 #b010))
(assert (distinct r3 #b000))
(check-sat)
(pop)
