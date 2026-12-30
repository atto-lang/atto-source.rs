; Four-vertex abstract reference for reverse dependency invalidation.
; Row i of the 16-bit graph contains the dependencies of importer i.
; All graphs, including self-edges, cycles and disconnected vertices, are allowed.
; This proves bounded set closure, not parser/hash/cache/compiler refinement.
(set-logic QF_BV)
(declare-const old (_ BitVec 16))
(declare-const new (_ BitVec 16))
(declare-const seed (_ BitVec 4))
(declare-const smaller (_ BitVec 4))
(declare-const closed (_ BitVec 4))
(define-fun subset ((a (_ BitVec 4)) (b (_ BitVec 4))) Bool
 (= (bvand a b) a))
(define-fun step ((g (_ BitVec 16)) (s (_ BitVec 4))) (_ BitVec 4)
 (bvor s
  (ite (distinct (bvand ((_ extract 3 0) g) s) #x0) #x1 #x0)
  (ite (distinct (bvand ((_ extract 7 4) g) s) #x0) #x2 #x0)
  (ite (distinct (bvand ((_ extract 11 8) g) s) #x0) #x4 #x0)
  (ite (distinct (bvand ((_ extract 15 12) g) s) #x0) #x8 #x0)))
(define-fun closure ((g (_ BitVec 16)) (s (_ BitVec 4))) (_ BitVec 4)
 (step g (step g (step g s))))
(define-fun union-g () (_ BitVec 16) (bvor old new))
(define-fun affected () (_ BitVec 4) (closure union-g seed))
; 1: original changed/removed paths cannot disappear from the result.
(push)(assert (not (subset seed affected)))(check-sat)(pop)
; 2: three rounds suffice to reach a fixed point for every four-vertex graph.
(push)(assert (distinct (step union-g affected) affected))(check-sat)(pop)
; 3: minimality: every closed superset of seed must include the result.
(push)(assert (subset seed closed))(assert (= (step union-g closed) closed))
(assert (not (subset affected closed)))(check-sat)(pop)
; 4: old edges must remain effective across edge removal.
(push)(assert (distinct (step old affected) affected))(check-sat)(pop)
; 5: new edges must become effective across insertion/rebinding.
(push)(assert (distinct (step new affected) affected))(check-sat)(pop)
; 6: adding changed seeds cannot exclude previously affected paths.
(push)(assert (subset smaller seed))
(assert (not (subset (closure union-g smaller) affected)))(check-sat)(pop)
; 7: no edges implies exactly the changed set.
(push)(assert (= union-g #x0000))(assert (distinct affected seed))(check-sat)(pop)
; 8: no changes implies no affected paths, even with cycles.
(push)(assert (= seed #x0))(assert (distinct affected #x0))(check-sat)(pop)
; 9: mixed old/new three-edge chain: 0->1 (old), 1->2 (new), 2->3 (old).
(push)(assert (= old #x0802))(assert (= new #x0040))(assert (= seed #x8))
(assert (= affected #xf))(check-sat)(pop)
; 10: a disconnected importer must remain excluded.
(push)(assert (= old #x0002))(assert (= new #x0000))(assert (= seed #x2))
(assert (= affected #x3))(check-sat)(pop)
; 11: a cycle reaches all its vertices without requiring a topological order.
(push)(assert (= old #x0012))(assert (= new #x0400))(assert (= seed #x1))
(assert (= affected #x3))(check-sat)(pop)
; 12: zero seed is feasible even in a fully connected graph.
(push)(assert (= old #xffff))(assert (= new #xffff))(assert (= seed #x0))
(assert (= affected #x0))(check-sat)(pop)
