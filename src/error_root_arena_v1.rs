//! Fixed-capacity, single-threaded Error root arena candidate.
//! A scalar message descriptor is borrowed from a separately managed lifetime.
//! This module is not guest lowering, a string owner, or an unwind certificate.
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_ARENA: AtomicUsize = AtomicUsize::new(1);
const MAX_SLOTS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArenaError {
    Capacity, Exhausted, Foreign, Stale, Occupied, Bounds, GenerationExhausted,
    DuplicateRoot, PreservedRoot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity { cell: usize, generation: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootToken { arena: usize, root: usize, generation: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Root { generation: u64, identity: Option<Identity> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell { generation: u64, refs: usize, message: u64 }
const EMPTY_ROOT: Root = Root { generation: 0, identity: None };
const EMPTY_CELL: Cell = Cell { generation: 0, refs: 0, message: 0 };

/// Inline storage; no operation allocates or exposes a raw pointer.
/// A copy of a token is a witness to one root, not an additional root.
/// Every publication advances that root's generation, even if its Error
/// identity is unchanged. Generation exhaustion fails closed.
pub struct ErrorRootArena<const C: usize, const R: usize> {
    arena: usize,
    cells: [Cell; C],
    roots: [Root; R],
}
impl<const C: usize, const R: usize> ErrorRootArena<C, R> {
    pub fn new() -> Result<Self, ArenaError> {
        if C == 0 || R == 0 || C > MAX_SLOTS || R > MAX_SLOTS {
            return Err(ArenaError::Capacity);
        }
        let mut current = NEXT_ARENA.load(Ordering::Relaxed);
        let arena = loop {
            let next = current.checked_add(1).ok_or(ArenaError::GenerationExhausted)?;
            match NEXT_ARENA.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break current,
                Err(observed) => current = observed,
            }
        };
        Ok(Self { arena, cells: [EMPTY_CELL; C], roots: [EMPTY_ROOT; R] })
    }
    fn resolve(&self, token: RootToken) -> Result<Identity, ArenaError> {
        if token.arena != self.arena { return Err(ArenaError::Foreign); }
        let root = self.roots.get(token.root).ok_or(ArenaError::Bounds)?;
        if root.generation != token.generation { return Err(ArenaError::Stale); }
        let id = root.identity.ok_or(ArenaError::Stale)?;
        let c = self.cells.get(id.cell).ok_or(ArenaError::Stale)?;
        if c.generation != id.generation || c.refs == 0 { return Err(ArenaError::Stale); }
        Ok(id)
    }
    fn destination(&self, dst: usize) -> Result<u64, ArenaError> {
        let r = self.roots.get(dst).ok_or(ArenaError::Bounds)?;
        if r.identity.is_some() { return Err(ArenaError::Occupied); }
        r.generation.checked_add(1).ok_or(ArenaError::GenerationExhausted)
    }
    fn publish(&mut self, dst: usize, generation: u64, identity: Identity) -> RootToken {
        self.roots[dst] = Root { generation, identity: Some(identity) };
        RootToken { arena: self.arena, root: dst, generation }
    }
    pub fn allocate(&mut self, dst: usize, message: u64) -> Result<RootToken, ArenaError> {
        let root_gen = self.destination(dst)?;
        let (index, cell) = self.cells.iter().enumerate()
            .find(|(_, c)| c.refs == 0 && c.generation != u64::MAX)
            .ok_or(ArenaError::Exhausted)?;
        let generation = cell.generation.checked_add(1).ok_or(ArenaError::GenerationExhausted)?;
        let id = Identity { cell: index, generation };
        self.cells[index] = Cell { generation, refs: 1, message };
        Ok(self.publish(dst, root_gen, id))
    }
    /// Move one root without changing the cell reference count.
    pub fn transfer(&mut self, source: RootToken, dst: usize) -> Result<RootToken, ArenaError> {
        let id = self.resolve(source)?;
        let root_gen = self.destination(dst)?;
        self.roots[source.root].identity = None;
        Ok(self.publish(dst, root_gen, id))
    }
    /// Create a distinct root (e.g. pin an in-flight exception).
    pub fn pin(&mut self, source: RootToken, dst: usize) -> Result<RootToken, ArenaError> {
        let id = self.resolve(source)?;
        let root_gen = self.destination(dst)?;
        let refs = self.cells[id.cell].refs.checked_add(1)
            .filter(|&n| n <= R).ok_or(ArenaError::Exhausted)?;
        self.cells[id.cell].refs = refs;
        Ok(self.publish(dst, root_gen, id))
    }
    /// Retire a root after preflight, without callbacks or fallible work.
    fn release_validated(&mut self, root: usize, id: Identity) {
        let refs = self.cells[id.cell].refs - 1;
        self.roots[root].identity = None;
        self.cells[id.cell].refs = refs;
        if refs == 0 { self.cells[id.cell].message = 0; }
    }
    /// Retire exactly the supplied root; clear message only on last release.
    pub fn release(&mut self, source: RootToken) -> Result<(), ArenaError> {
        let id = self.resolve(source)?;
        self.release_validated(source.root, id);
        Ok(())
    }
    /// Prevalidate the complete cleanup list. A duplicate token is not a
    /// second ownership root, and the outgoing root must not be released.
    fn cleanup_plan(&self, cleanup: &[RootToken], preserve: Option<usize>)
        -> Result<[Option<Identity>; R], ArenaError>
    {
        if cleanup.len() > R { return Err(ArenaError::Bounds); }
        let mut plan = [None; R];
        let mut seen = [false; R];
        for (ordinal, &token) in cleanup.iter().enumerate() {
            let id = self.resolve(token)?;
            if preserve == Some(token.root) { return Err(ArenaError::PreservedRoot); }
            if seen[token.root] { return Err(ArenaError::DuplicateRoot); }
            seen[token.root] = true;
            plan[ordinal] = Some(id);
        }
        Ok(plan)
    }
    fn apply_cleanup(&mut self, cleanup: &[RootToken], plan: &[Option<Identity>; R]) {
        // All roots were validated and distinct; retiring one cannot
        // invalidate another root to the same live cell.
        for i in (0..cleanup.len()).rev() {
            self.release_validated(cleanup[i].root, plan[i].expect("prevalidated root"));
        }
    }
    /// Release a complete lexical scope in reverse registration order.
    /// On any semantic rejection, all roots and cells are unchanged.
    pub fn release_scope(&mut self, cleanup: &[RootToken]) -> Result<(), ArenaError> {
        let plan = self.cleanup_plan(cleanup, None)?;
        self.apply_cleanup(cleanup, &plan);
        Ok(())
    }
    /// Transfer an outgoing exception/Result root before retiring locals.
    /// This is a synchronous root transaction, not execution of user defer
    /// bodies or an actual compiler control-flow completeness certificate.
    pub fn settle_exit(&mut self, source: RootToken, dst: usize, cleanup: &[RootToken])
        -> Result<RootToken, ArenaError>
    {
        let id = self.resolve(source)?;
        let root_gen = self.destination(dst)?;
        let plan = self.cleanup_plan(cleanup, Some(source.root))?;
        // Nothing after this point can fail under the private arena invariant.
        self.roots[source.root].identity = None;
        let result = self.publish(dst, root_gen, id);
        self.apply_cleanup(cleanup, &plan);
        Ok(result)
    }
    pub fn message(&self, source: RootToken) -> Result<u64, ArenaError> {
        Ok(self.cells[self.resolve(source)?.cell].message)
    }
    pub fn same_identity(&self, a: RootToken, b: RootToken) -> Result<bool, ArenaError> {
        Ok(self.resolve(a)? == self.resolve(b)?)
    }
    pub fn live_cells(&self) -> usize { self.cells.iter().filter(|c| c.refs != 0).count() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_root_arena_reuse_and_exception_pin() {
        let mut a = ErrorRootArena::<1, 3>::new().unwrap();
        for message in 0..10000 {
            let owner = a.allocate(0, message).unwrap();
            let pending = a.pin(owner, 1).unwrap();
            assert!(a.same_identity(owner, pending).unwrap());
            a.release(owner).unwrap();
            assert_eq!(a.message(owner), Err(ArenaError::Stale));
            assert_eq!(a.allocate(0, 7), Err(ArenaError::Exhausted));
            let caught = a.transfer(pending, 2).unwrap();
            assert_eq!(a.message(pending), Err(ArenaError::Stale));
            assert_eq!(a.message(caught), Ok(message));
            a.release(caught).unwrap();
            assert_eq!(a.live_cells(), 0);
            assert_eq!(a.release(caught), Err(ArenaError::Stale));
        }
    }
    #[test]
    fn error_root_arena_root_aba_and_foreign_tokens() {
        let mut a = ErrorRootArena::<2, 3>::new().unwrap();
        let mut b = ErrorRootArena::<2, 3>::new().unwrap();
        let x = a.allocate(0, 7).unwrap();
        let y = a.allocate(1, 7).unwrap();
        assert_eq!(a.same_identity(x, y), Ok(false));
        let first = a.pin(x, 2).unwrap();
        a.release(first).unwrap();
        let second = a.pin(x, 2).unwrap();
        assert_eq!(a.release(first), Err(ArenaError::Stale));
        assert_eq!(a.same_identity(x, second), Ok(true));
        assert_eq!(b.release(second), Err(ArenaError::Foreign));
        let snapshot = (a.cells, a.roots);
        assert_eq!(a.transfer(x, 1), Err(ArenaError::Occupied));
        assert_eq!(a.pin(x, 3), Err(ArenaError::Bounds));
        assert_eq!((a.cells, a.roots), snapshot);
    }
    #[test]
    fn error_root_arena_scope_settlement_preserves_outgoing_identity() {
        let mut a = ErrorRootArena::<2, 5>::new().unwrap();
        for message in 0..10000 {
            let owner = a.allocate(0, message).unwrap();
            let sibling = a.allocate(1, message).unwrap();
            let pending = a.pin(owner, 2).unwrap();
            let witness = a.pin(owner, 3).unwrap();
            let result = a.settle_exit(pending, 4, &[owner, sibling]).unwrap();
            assert_eq!(a.message(result), Ok(message));
            assert_eq!(a.same_identity(result, witness), Ok(true));
            assert_eq!(a.message(pending), Err(ArenaError::Stale));
            assert_eq!(a.message(owner), Err(ArenaError::Stale));
            assert_eq!(a.message(sibling), Err(ArenaError::Stale));
            assert_eq!(a.live_cells(), 1);
            a.release_scope(&[witness, result]).unwrap();
            assert_eq!(a.live_cells(), 0);
        }
    }
    #[test]
    fn error_root_arena_scope_rejection_is_atomic() {
        let mut a = ErrorRootArena::<2, 5>::new().unwrap();
        let mut b = ErrorRootArena::<1, 1>::new().unwrap();
        let x = a.allocate(0, 42).unwrap();
        let y = a.allocate(1, 23).unwrap();
        let p = a.pin(x, 2).unwrap();
        let foreign = b.allocate(0, 0).unwrap();
        let stale = a.pin(y, 3).unwrap();
        a.release(stale).unwrap();
        let snapshot = (a.cells, a.roots);
        assert_eq!(a.settle_exit(p, 4, &[x, y, x]), Err(ArenaError::DuplicateRoot));
        assert_eq!(a.settle_exit(p, 4, &[x, p]), Err(ArenaError::PreservedRoot));
        assert_eq!(a.settle_exit(p, 4, &[x, stale]), Err(ArenaError::Stale));
        assert_eq!(a.settle_exit(p, 4, &[x, foreign]), Err(ArenaError::Foreign));
        assert_eq!(a.settle_exit(p, 1, &[x]), Err(ArenaError::Occupied));
        assert_eq!(a.release_scope(&[x, x]), Err(ArenaError::DuplicateRoot));
        assert_eq!(a.release_scope(&[x, stale]), Err(ArenaError::Stale));
        assert_eq!(a.release_scope(&[x, foreign]), Err(ArenaError::Foreign));
        assert_eq!((a.cells, a.roots), snapshot);
        let result = a.settle_exit(p, 4, &[x, y]).unwrap();
        assert_eq!(a.message(result), Ok(42));
        a.release_scope(&[result]).unwrap();
        assert_eq!(a.live_cells(), 0);
    }
    #[test]
    fn error_root_arena_generation_exhaustion_is_atomic() {
        let mut a = ErrorRootArena::<1, 2>::new().unwrap();
        a.cells[0].generation = u64::MAX - 1;
        a.roots[0].generation = u64::MAX - 1;
        let last = a.allocate(0, 5).unwrap();
        let snapshot = (a.cells, a.roots);
        assert_eq!(a.transfer(last, 0), Err(ArenaError::Occupied));
        assert_eq!((a.cells, a.roots), snapshot);
        a.release(last).unwrap();
        let snapshot = (a.cells, a.roots);
        assert_eq!(a.allocate(0, 6), Err(ArenaError::GenerationExhausted));
        assert_eq!(a.allocate(1, 6), Err(ArenaError::Exhausted));
        assert_eq!((a.cells, a.roots), snapshot);
    }
}
