//! Snapshot-local structural nominal matching, compatible with Java V1.
//! The caller-supplied scope and completeness are assumptions, not authority.
use crate::sha256::hex_digest as digest;
use std::{collections::VecDeque, fmt::Write};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub id: usize,
    pub parents: Vec<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence { Yes, No, Unknown }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload { Exact, UpperBoundOpen, UpperBoundClosed }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub snapshot: String,
    pub ordinal: usize,
}
pub struct Snapshot {
    digest: String,
    ancestors: Vec<u128>,
    complete: bool,
}
impl Snapshot {
    pub fn digest(&self) -> &str { &self.digest }
    pub fn key(&self, ordinal: usize) -> Option<Key> {
        (ordinal < self.ancestors.len()).then(|| Key { snapshot: self.digest.clone(), ordinal })
    }
    fn local(&self, key: &Key) -> bool {
        key.snapshot == self.digest && key.ordinal < self.ancestors.len()
    }
    pub fn match_keys(&self, expected: &str, payload: &Key, mode: Payload, handler: &Key) -> Evidence {
        if !self.complete || expected != self.digest || !self.local(payload) || !self.local(handler) {
            return Evidence::Unknown;
        }
        let h = 1u128 << handler.ordinal;
        let p = 1u128 << payload.ordinal;
        if self.ancestors[payload.ordinal] & h != 0 { return Evidence::Yes; }
        match mode {
            Payload::Exact => Evidence::No,
            Payload::UpperBoundOpen => Evidence::Unknown,
            Payload::UpperBoundClosed => {
                if self.ancestors.iter().any(|a| a & (p | h) == (p | h)) {
                    Evidence::Unknown
                } else { Evidence::No }
            }
        }
    }
}

/// Validate structural ancestry and produce the exact Java V1 digest.
/// This does not authenticate scope, completeness, declarations or provenance.
pub fn validate(scope: &str, types: &[Type], complete: bool) -> Result<Snapshot, String> {
    let n = types.len();
    if scope.len() != 64 || !scope.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || n == 0 || n > 128 {
        return Err("invalid nominal scope or inventory".into());
    }
    let mut children = vec![Vec::new(); n];
    let mut pending = vec![0usize; n];
    let mut ancestors: Vec<u128> = (0..n).map(|i| 1u128 << i).collect();
    let mut edges = 0usize;
    for (i, t) in types.iter().enumerate() {
        if t.id != i || (i == 0 && !t.parents.is_empty()) || t.parents.len() > n {
            return Err("invalid type inventory".into());
        }
        edges += t.parents.len();
        if edges > 4096 { return Err("edge budget".into()); }
        let mut distinct = 0u128;
        for &p in &t.parents {
            if p >= n || p == i || distinct & (1u128 << p) != 0 {
                return Err("invalid parent".into());
            }
            distinct |= 1u128 << p;
            children[p].push(i);
            pending[i] += 1;
        }
    }
    let mut queue: VecDeque<usize> = (0..n).filter(|&i| pending[i] == 0).collect();
    let mut visited = 0;
    while let Some(p) = queue.pop_front() {
        visited += 1;
        let inherited = ancestors[p];
        for &child in &children[p] {
            ancestors[child] |= inherited;
            pending[child] -= 1;
            if pending[child] == 0 { queue.push_back(child); }
        }
    }
    if visited != n { return Err("cyclic ancestry".into()); }
    if complete && ancestors.iter().any(|a| a & 1 == 0) {
        return Err("unproven error root".into());
    }
    let mut canonical = format!("atto-nominal-snapshot-v1\n{scope}\n{}\n",
        if complete { "COMPLETE_ASSUMED" } else { "PARTIAL" });
    for t in types {
        write!(canonical, "T\t{}", t.id).unwrap();
        let mut parents = t.parents.clone();
        parents.sort_unstable();
        for p in parents { write!(canonical, "\t{p}").unwrap(); }
        canonical.push('\n');
    }
    writeln!(canonical, "Z\t{n}").unwrap();
    Ok(Snapshot { digest: digest(canonical.as_bytes()), ancestors, complete })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn java_v1_contract_ledger() {
        let scope = "a".repeat(64);
        let foreign = "b".repeat(64);
        let mut ledger = String::new();
        let mut rooted = 0;
        let mut decisions = 0;
        for mask in 0..1024u32 {
            let mut bit = 0;
            let types: Vec<Type> = (0..5).map(|i| {
                let parents = (0..i).filter(|_| {
                    let enabled = mask & (1 << bit) != 0;
                    bit += 1;
                    enabled
                }).collect();
                Type { id: i, parents }
            }).collect();
            let partial = validate(&scope, &types, false).unwrap();
            let mut reordered = types.clone();
            for t in &mut reordered { t.parents.reverse(); }
            assert_eq!(partial.digest(), validate(&scope, &reordered, false).unwrap().digest());
            write!(ledger, "{mask}\t{}\t", partial.digest()).unwrap();
            let Ok(local) = validate(&scope, &types, true) else {
                ledger.push_str("-\t-\n");
                continue;
            };
            rooted += 1;
            let other = validate(&foreign, &types, true).unwrap();
            assert_ne!(local.digest(), partial.digest());
            assert_ne!(local.digest(), other.digest());
            write!(ledger, "{}\t", local.digest()).unwrap();
            for p in 0..5 {
                for h in 0..5 {
                    for mode in [Payload::Exact, Payload::UpperBoundOpen, Payload::UpperBoundClosed] {
                        let pk = local.key(p).unwrap();
                        let hk = local.key(h).unwrap();
                        let result = local.match_keys(local.digest(), &pk, mode, &hk);
                        ledger.push(match result { Evidence::Yes => 'Y', Evidence::No => 'N', Evidence::Unknown => 'U' });
                        decisions += 1;
                        assert_eq!(local.match_keys(other.digest(), &pk, mode, &hk), Evidence::Unknown);
                        assert_eq!(local.match_keys(local.digest(), &other.key(p).unwrap(), mode, &hk), Evidence::Unknown);
                        assert_eq!(local.match_keys(local.digest(), &pk, mode, &other.key(h).unwrap()), Evidence::Unknown);
                        assert_eq!(partial.match_keys(partial.digest(), &partial.key(p).unwrap(), mode, &partial.key(h).unwrap()), Evidence::Unknown);
                    }
                }
            }
            ledger.push('\n');
        }
        assert_eq!((rooted, decisions, ledger.len()), (315, 23625, 117821));
        assert_eq!(digest(ledger.as_bytes()), "db5eb3fafd543768feef8c5fb7f96b3d27ff2e6ad4c3af8764ca71546035146e");
    }
    #[test]
    fn malformed_hierarchies_and_boundary_ordinals() {
        let scope = "a".repeat(64);
        for types in [
            vec![],
            vec![Type { id: 0, parents: vec![0] }],
            vec![Type { id: 0, parents: vec![] }, Type { id: 1, parents: vec![0,0] }],
            vec![Type { id: 0, parents: vec![] }, Type { id: 1, parents: vec![2] }],
            vec![Type { id: 0, parents: vec![] }, Type { id: 1, parents: vec![2] }, Type { id: 2, parents: vec![1] }],
        ] {
            assert!(validate(&scope, &types, false).is_err());
        }
        let types: Vec<Type> = (0..128).map(|id| Type { id, parents: if id == 0 { vec![] } else { vec![id-1] } }).collect();
        let s = validate(&scope, &types, true).unwrap();
        assert_eq!(s.match_keys(s.digest(), &s.key(127).unwrap(), Payload::Exact, &s.key(0).unwrap()), Evidence::Yes);
        assert!(s.key(128).is_none());
        let bad = Key { snapshot: s.digest().into(), ordinal: 128 };
        assert_eq!(s.match_keys(s.digest(), &bad, Payload::Exact, &s.key(0).unwrap()), Evidence::Unknown);
        assert!(validate(&"A".repeat(64), &types, true).is_err());
    }
}
