//! Portable verifier prototype for a straight-line successful transition path.
//! Frontends must separately prove CFG dominance, rollback and resource bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Pure,
    Blocking,
    Suspending,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub actor: u64,
    pub epoch: u64,
    pub version: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Guard(Effect),
    Read(u16),
    Release(u16),
    Stage(u16),
    Fence(Stamp),
    Commit(Stamp),
    Publish,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Effect,
    Alias,
    Order,
    Stale,
    Bounds,
}
pub fn verify(path: &[Op], base: Stamp, fields: u16) -> Result<(), (usize, Error)> {
    use std::collections::BTreeSet;
    use Op::*;
    let mut reads = BTreeSet::new();
    let mut writes = BTreeSet::new();
    let (mut fenced, mut committed, mut published) = (false, false, false);
    for (pc, op) in path.iter().enumerate() {
        if committed && !matches!(op, Publish) {
            return Err((pc, Error::Order));
        }
        if fenced && !matches!(op, Commit(_)) {
            return Err((pc, Error::Order));
        }
        match *op {
            Guard(Effect::Pure) if writes.is_empty() => (),
            Guard(Effect::Pure) => return Err((pc, Error::Order)),
            Guard(_) => return Err((pc, Error::Effect)),
            Read(f) | Stage(f) | Release(f) if f >= fields => return Err((pc, Error::Bounds)),
            Read(f) if !writes.contains(&f) && reads.insert(f) => (),
            Release(f) if reads.remove(&f) => (),
            Stage(f) if !reads.contains(&f) && writes.insert(f) => (),
            Read(_) | Stage(_) | Release(_) => return Err((pc, Error::Alias)),
            Fence(stamp) if stamp == base && reads.is_empty() => fenced = true,
            Fence(_) => return Err((pc, Error::Stale)),
            Commit(s)
                if fenced
                    && s.actor == base.actor
                    && s.epoch == base.epoch
                    && base.version.checked_add(1) == Some(s.version) =>
            {
                committed = true;
                fenced = false
            }
            Commit(_) => return Err((pc, Error::Stale)),
            Publish if committed && !published => published = true,
            Publish => return Err((pc, Error::Order)),
        }
    }
    if committed {
        Ok(())
    } else {
        Err((path.len(), Error::Order))
    }
}
#[test]
fn valid_and_mutated_paths() {
    use Op::*;
    let a = Stamp {
        actor: 1,
        epoch: 2,
        version: 3,
    };
    let b = Stamp { version: 4, ..a };
    let p = [
        Read(0),
        Guard(Effect::Pure),
        Release(0),
        Stage(0),
        Fence(a),
        Commit(b),
        Publish,
    ];
    assert_eq!(verify(&p, a, 1), Ok(()));
    for (i, op) in [
        (0, Read(1)),
        (1, Guard(Effect::Suspending)),
        (1, Guard(Effect::Blocking)),
        (2, Stage(0)),
        (3, Publish),
        (4, Fence(b)),
        (5, Commit(a)),
        (6, Commit(b)),
    ] {
        let mut bad = p;
        bad[i] = op;
        assert!(verify(&bad, a, 1).is_err(), "{bad:?}")
    }
    assert!(verify(&p[..5], a, 1).is_err());
}

#[test]
fn one_commit_cannot_authorize_two_publications_or_wrap() {
    use Op::*;
    let base = Stamp { actor: 1, epoch: 2, version: 3 };
    let next = Stamp { version: 4, ..base };
    let replay = [Fence(base), Commit(next), Publish, Publish];
    assert_eq!(verify(&replay[..2], base, 0), Ok(()));
    assert_eq!(verify(&replay[..3], base, 0), Ok(()));
    assert_eq!(verify(&replay, base, 0), Err((3, Error::Order)));
    for stale in [Stamp { epoch: 3, ..next }, Stamp { actor: 2, ..next }] {
        assert_eq!(verify(&[Fence(base), Commit(stale)], base, 0), Err((1, Error::Stale)));
    }
    let last = Stamp { version: u64::MAX, ..base };
    assert_eq!(verify(&[Fence(last), Commit(Stamp { version: 0, ..base })], last, 0),
               Err((1, Error::Stale)));
}
