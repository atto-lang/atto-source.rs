//! Host-only bounded e-graph and equality-saturation reference for pure checked
//! scalar expressions. Not connected to parser, optimizer, lowering or codegen.
//!
//! E-nodes contain only `i64` constants, `neg`, `add` and `mul`. Rewrites are
//! restricted to identities that preserve checked signed 64-bit results:
//! `x + 0`, `x * 1`, `x * 0`, commutativity and double negation. Associativity
//! and distributivity are deliberately excluded because regrouping can change
//! overflow behavior. Unions supplied by a caller are asserted equalities; this
//! module does not prove them sound for arbitrary effects or trapping operands.

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_NODES: usize = 512;
pub const MAX_ITERATIONS: usize = 64;
pub const MAX_UNIONS: usize = 10_000;
pub const MAX_EXTRACT_DEPTH: usize = 128;

pub type Id = u32;
type Result<T> = std::result::Result<T, EgraphError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EgraphError {
    InvalidId,
    NodeBudget,
    StepBudget,
    ExtractionFailed,
    ExtractionDepth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Node {
    Num(i64),
    Neg(Id),
    Add(Id, Id),
    Mul(Id, Id),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Expr {
    Num(i64),
    Neg(Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Checked evaluation under the same signed 64-bit rules used by the
    /// admitted scalar profile. `None` means an overflow trap.
    pub fn eval(&self) -> Option<i64> {
        match self {
            Self::Num(value) => Some(*value),
            Self::Neg(value) => value.eval()?.checked_neg(),
            Self::Add(left, right) => left.eval()?.checked_add(right.eval()?),
            Self::Mul(left, right) => left.eval()?.checked_mul(right.eval()?),
        }
    }
}

impl core::fmt::Display for Expr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Num(value) => write!(f, "{value}"),
            Self::Neg(value) => write!(f, "(-{value})"),
            Self::Add(left, right) => write!(f, "({left} + {right})"),
            Self::Mul(left, right) => write!(f, "({left} * {right})"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Saturation {
    pub iterations: u32,
    pub unions: u32,
    pub added_nodes: u32,
    pub saturated: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EGraph {
    parent: Vec<Id>,
    classes: BTreeMap<Id, BTreeSet<Node>>,
    hashcons: BTreeMap<Node, Id>,
    unions: u32,
}

impl EGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn find(&self, id: Id) -> Result<Id> {
        if id as usize >= self.parent.len() {
            return Err(EgraphError::InvalidId);
        }
        let mut root = id;
        while self.parent[root as usize] != root {
            root = self.parent[root as usize];
        }
        Ok(root)
    }

    fn canonical(&self, node: Node) -> Result<Node> {
        Ok(match node {
            Node::Num(value) => Node::Num(value),
            Node::Neg(value) => Node::Neg(self.find(value)?),
            Node::Add(left, right) => Node::Add(self.find(left)?, self.find(right)?),
            Node::Mul(left, right) => Node::Mul(self.find(left)?, self.find(right)?),
        })
    }

    pub fn add_node(&mut self, node: Node) -> Result<Id> {
        let node = self.canonical(node)?;
        if let Some(&id) = self.hashcons.get(&node) {
            return Ok(id);
        }
        if self.parent.len() >= MAX_NODES {
            return Err(EgraphError::NodeBudget);
        }
        let id = self.parent.len() as Id;
        self.parent.push(id);
        self.classes.insert(id, BTreeSet::from([node]));
        self.hashcons.insert(node, id);
        Ok(id)
    }

    pub fn num(&mut self, value: i64) -> Result<Id> {
        self.add_node(Node::Num(value))
    }

    pub fn neg(&mut self, value: Id) -> Result<Id> {
        self.add_node(Node::Neg(value))
    }

    pub fn add_expr(&mut self, left: Id, right: Id) -> Result<Id> {
        self.add_node(Node::Add(left, right))
    }

    pub fn mul_expr(&mut self, left: Id, right: Id) -> Result<Id> {
        self.add_node(Node::Mul(left, right))
    }

    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    pub fn node_count(&self) -> usize {
        self.parent.len()
    }

    pub fn union(&mut self, left: Id, right: Id) -> Result<bool> {
        let left = self.find(left)?;
        let right = self.find(right)?;
        if left == right {
            return Ok(false);
        }
        if self.unions as usize >= MAX_UNIONS {
            return Err(EgraphError::StepBudget);
        }
        let (keep, drop) = if left < right {
            (left, right)
        } else {
            (right, left)
        };
        self.parent[drop as usize] = keep;
        self.unions += 1;
        self.rebuild()?;
        Ok(true)
    }

    /// Reestablish congruence closure after a union. The bounded implementation
    /// may repeat full rebuilds but never publishes inconsistent classes.
    fn rebuild(&mut self) -> Result<()> {
        loop {
            let flattened: Vec<(Id, Node)> = self
                .classes
                .iter()
                .flat_map(|(&owner, nodes)| nodes.iter().map(move |&node| (owner, node)))
                .collect();
            let mut next_classes: BTreeMap<Id, BTreeSet<Node>> = BTreeMap::new();
            let mut next_hashcons: BTreeMap<Node, Id> = BTreeMap::new();
            let mut merged = false;
            for (owner, raw) in flattened {
                let owner = self.find(owner)?;
                let node = self.canonical(raw)?;
                if let Some(&existing) = next_hashcons.get(&node) {
                    if existing != owner {
                        let (keep, drop) = if existing < owner {
                            (existing, owner)
                        } else {
                            (owner, existing)
                        };
                        self.parent[drop as usize] = keep;
                        merged = true;
                        break;
                    }
                }
                next_hashcons.insert(node, owner);
                next_classes.entry(owner).or_default().insert(node);
            }
            if merged {
                continue;
            }
            self.classes = next_classes;
            self.hashcons = next_hashcons;
            return Ok(());
        }
    }

    fn has_constant(&self, id: Id, value: i64) -> Result<bool> {
        let root = self.find(id)?;
        Ok(self
            .classes
            .get(&root)
            .is_some_and(|nodes| nodes.contains(&Node::Num(value))))
    }

    fn constant(&mut self, value: i64) -> Result<Id> {
        self.num(value)
    }

    /// Saturate the built-in identities. Returns an error when the bounded
    /// iteration, union or node budget is exhausted; no partial proof is
    /// reported as saturated.
    pub fn saturate(&mut self) -> Result<Saturation> {
        let mut stats = Saturation::default();
        let start_unions = self.unions;
        for iteration in 1..=MAX_ITERATIONS {
            let before_nodes = self.node_count();
            let mut changed = false;
            let snapshot: Vec<(Id, Node)> = self
                .classes
                .iter()
                .flat_map(|(&owner, nodes)| nodes.iter().map(move |&node| (owner, node)))
                .collect();
            for (owner, node) in snapshot {
                let class = self.find(owner)?;
                match node {
                    Node::Num(_) => {}
                    Node::Neg(value) => {
                        let child = self.find(value)?;
                        let inner = self.classes.get(&child).and_then(|nodes| {
                            nodes.iter().find_map(|node| match node {
                                Node::Neg(inner) => Some(*inner),
                                _ => None,
                            })
                        });
                        if let Some(inner) = inner {
                            changed |= self.union(class, inner)?;
                        }
                    }
                    Node::Add(left, right) => {
                        if self.has_constant(left, 0)? {
                            changed |= self.union(class, right)?;
                        }
                        if self.has_constant(right, 0)? {
                            changed |= self.union(class, left)?;
                        }
                        let mirror = self.add_node(Node::Add(right, left))?;
                        if self.find(mirror)? != self.find(class)? {
                            changed |= self.union(class, mirror)?;
                        }
                    }
                    Node::Mul(left, right) => {
                        let zero = self.constant(0)?;
                        if self.has_constant(left, 1)? || self.has_constant(right, 1)? {
                            let other = if self.has_constant(left, 1)? {
                                right
                            } else {
                                left
                            };
                            changed |= self.union(class, other)?;
                        }
                        if self.has_constant(left, 0)? || self.has_constant(right, 0)? {
                            changed |= self.union(class, zero)?;
                        }
                        let mirror = self.add_node(Node::Mul(right, left))?;
                        if self.find(mirror)? != self.find(class)? {
                            changed |= self.union(class, mirror)?;
                        }
                    }
                }
            }
            stats.iterations = iteration as u32;
            stats.added_nodes += (self.node_count() - before_nodes) as u32;
            stats.unions = self.unions - start_unions;
            if !changed {
                stats.saturated = true;
                return Ok(stats);
            }
        }
        Err(EgraphError::StepBudget)
    }

    /// Extract the cheapest finite expression by fixed-point relaxation.
    /// Costs are positive, so every selected child is strictly cheaper than its
    /// parent and reconstruction cannot cycle.
    pub fn extract(&self, id: Id) -> Result<Expr> {
        let mut best: BTreeMap<Id, (u64, Node)> = BTreeMap::new();
        let mut converged = false;
        for _ in 0..MAX_NODES * 4 {
            let mut changed = false;
            for (&owner, nodes) in &self.classes {
                let owner = self.find(owner)?;
                for &node in nodes {
                    let cost = match node {
                        Node::Num(_) => Some(1),
                        Node::Neg(value) => self
                            .find(value)
                            .ok()
                            .and_then(|root| best.get(&root))
                            .map(|(cost, _)| cost.saturating_add(1)),
                        Node::Add(left, right) | Node::Mul(left, right) => {
                            let left = self.find(left).ok().and_then(|root| best.get(&root));
                            let right = self.find(right).ok().and_then(|root| best.get(&root));
                            match (left, right) {
                                (Some(left), Some(right)) => Some(
                                    left.0
                                        .saturating_add(right.0)
                                        .saturating_add(1),
                                ),
                                _ => None,
                            }
                        }
                    };
                    let Some(cost) = cost else {
                        continue;
                    };
                    let candidate = (cost, node);
                    if best.get(&owner).is_none_or(|current| candidate < *current) {
                        best.insert(owner, candidate);
                        changed = true;
                    }
                }
            }
            if !changed {
                converged = true;
                break;
            }
        }
        if !converged {
            return Err(EgraphError::StepBudget);
        }
        let root = self.find(id)?;
        if !best.contains_key(&root) {
            return Err(EgraphError::ExtractionFailed);
        }
        self.build(root, &best, 0)
    }

    fn build(
        &self,
        id: Id,
        best: &BTreeMap<Id, (u64, Node)>,
        depth: usize,
    ) -> Result<Expr> {
        if depth > MAX_EXTRACT_DEPTH {
            return Err(EgraphError::ExtractionDepth);
        }
        let root = self.find(id)?;
        let (_, node) = best.get(&root).ok_or(EgraphError::ExtractionFailed)?;
        Ok(match *node {
            Node::Num(value) => Expr::Num(value),
            Node::Neg(value) => Expr::Neg(Box::new(self.build(value, best, depth + 1)?)),
            Node::Add(left, right) => Expr::Add(
                Box::new(self.build(left, best, depth + 1)?),
                Box::new(self.build(right, best, depth + 1)?),
            ),
            Node::Mul(left, right) => Expr::Mul(
                Box::new(self.build(left, best, depth + 1)?),
                Box::new(self.build(right, best, depth + 1)?),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashcons_deduplicates_and_rejects_unknown_ids() {
        let mut graph = EGraph::new();
        let one = graph.num(1).unwrap();
        let two = graph.num(2).unwrap();
        let sum = graph.add_expr(one, two).unwrap();
        assert_eq!(graph.add_expr(one, two).unwrap(), sum);
        assert_eq!(graph.node_count(), 3);
        assert!(graph.find(99).is_err());
        assert!(graph.neg(99).is_err());
    }

    #[test]
    fn union_rebuilds_congruence() {
        let mut graph = EGraph::new();
        let a = graph.num(1).unwrap();
        let b = graph.num(2).unwrap();
        let c = graph.num(3).unwrap();
        let d = graph.num(4).unwrap();
        let left = graph.add_expr(a, b).unwrap();
        let right = graph.add_expr(c, d).unwrap();
        assert_ne!(graph.find(left).unwrap(), graph.find(right).unwrap());
        assert!(graph.union(a, c).unwrap());
        assert!(graph.union(b, d).unwrap());
        assert_eq!(graph.find(left).unwrap(), graph.find(right).unwrap());
        assert_eq!(graph.class_count(), 3);
    }

    #[test]
    fn identities_extract_the_cheaper_term() {
        let mut graph = EGraph::new();
        let seven = graph.num(7).unwrap();
        let zero = graph.num(0).unwrap();
        let one = graph.num(1).unwrap();
        let add_zero = graph.add_expr(seven, zero).unwrap();
        let mul_one = graph.mul_expr(seven, one).unwrap();
        let zero_left = graph.mul_expr(zero, seven).unwrap();
        let stats = graph.saturate().unwrap();
        assert!(stats.saturated);
        assert_eq!(graph.extract(add_zero).unwrap(), Expr::Num(7));
        assert_eq!(graph.extract(mul_one).unwrap(), Expr::Num(7));
        assert_eq!(graph.extract(zero_left).unwrap(), Expr::Num(0));
        assert_eq!(graph.extract(add_zero).unwrap().eval(), Some(7));
    }

    #[test]
    fn double_negation_and_cyclic_union_terminate() {
        let mut graph = EGraph::new();
        let five = graph.num(5).unwrap();
        let neg = graph.neg(five).unwrap();
        let twice = graph.neg(neg).unwrap();
        assert_eq!(graph.extract(twice).unwrap().eval(), Some(5));
        let zero = graph.num(0).unwrap();
        let cycle_node = graph.add_expr(five, zero).unwrap();
        assert!(graph.union(five, cycle_node).unwrap());
        let stats = graph.saturate().unwrap();
        assert!(stats.saturated);
        assert_eq!(graph.extract(five).unwrap(), Expr::Num(5));
        assert_eq!(graph.extract(five).unwrap().eval(), Some(5));
    }

    #[test]
    fn saturation_is_idempotent() {
        let mut graph = EGraph::new();
        let value = graph.num(9).unwrap();
        let zero = graph.num(0).unwrap();
        graph.add_expr(value, zero).unwrap();
        let first = graph.saturate().unwrap();
        let second = graph.saturate().unwrap();
        assert!(first.saturated && second.saturated);
        assert_eq!(second.added_nodes, 0);
        assert_eq!(second.unions, 0);
    }

    #[test]
    fn randomized_checked_evaluation_is_preserved() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..200 {
            let mut graph = EGraph::new();
            fn generate(graph: &mut EGraph, depth: usize, random: &mut impl FnMut() -> u64) -> Id {
                if depth == 0 || random() % 4 == 0 {
                    return graph.num((random() % 7) as i64 - 3).unwrap();
                }
                let left = generate(graph, depth - 1, random);
                let right = generate(graph, depth - 1, random);
                match random() % 4 {
                    0 => graph.add_expr(left, right).unwrap(),
                    1 => graph.mul_expr(left, right).unwrap(),
                    2 => graph.neg(left).unwrap(),
                    _ => {
                        let negated = graph.neg(right).unwrap();
                        graph.add_expr(left, negated).unwrap()
                    }
                }
            }
            let root = generate(&mut graph, 4, &mut random);
            let original = graph.extract(root).unwrap();
            graph.saturate().unwrap();
            let extracted = graph.extract(root).unwrap();
            assert_eq!(original.eval(), extracted.eval());
        }
    }

    #[test]
    fn budgets_and_invalid_extraction_fail_closed() {
        let mut graph = EGraph::new();
        for value in 0..MAX_NODES as i64 {
            graph.num(value).unwrap();
        }
        assert_eq!(graph.num(i64::MAX), Err(EgraphError::NodeBudget));
        assert_eq!(graph.extract(0), Ok(Expr::Num(0)));
        assert_eq!(graph.extract(999), Err(EgraphError::InvalidId));
    }
}
