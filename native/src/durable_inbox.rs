//! Bounded ordered inbox for one authenticated producer stream per actor.
//! The supervisor serializes updates. Persist staged state, pending inputs
//! and retained receipts together before publishing acceptance or a reply.
//! Sequence numbers start at one and never wrap. The two contiguous ranges
//! end at committed and start at committed+1, so no per-entry id is needed.
use std::collections::VecDeque;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid,
    Gap,
    Conflict,
    Expired,
    Full,
    Exhausted,
    OutOfOrder,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Offer<'a, R> {
    Staged,
    Pending,
    Replay(&'a R),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbox<M, R, const N: usize> {
    committed: u64,
    pending: VecDeque<M>,
    history: VecDeque<(M, R)>,
}

impl<M: Eq, R, const N: usize> Inbox<M, R, N> {
    /// Validate the canonical window lengths after decoding a trusted,
    /// identity-bound checkpoint. The codec must bound lengths before allocation.
    pub fn restore(committed: u64, pending: Vec<M>, history: Vec<(M, R)>) -> Result<Self, Failure> {
        if N == 0 || pending.len() > N || history.len() as u64 != committed.min(N as u64) {
            return Err(Failure::Invalid);
        }
        committed
            .checked_add(pending.len() as u64)
            .ok_or(Failure::Exhausted)?;
        Ok(Self {
            committed,
            pending: pending.into(),
            history: history.into(),
        })
    }
    pub fn committed(&self) -> u64 {
        self.committed
    }
    pub fn pending(&self) -> &VecDeque<M> {
        &self.pending
    }
    pub fn history(&self) -> &VecDeque<(M, R)> {
        &self.history
    }

    pub fn offer(&mut self, id: u64, input: M) -> Result<Offer<'_, R>, Failure> {
        if id == 0 {
            return Err(Failure::Invalid);
        }
        if id <= self.committed {
            let age = self.committed - id;
            if age >= self.history.len() as u64 {
                return Err(Failure::Expired);
            }
            let (old, reply) = &self.history[self.history.len() - 1 - age as usize];
            if *old != input {
                return Err(Failure::Conflict);
            }
            return Ok(Offer::Replay(reply));
        }
        let index = id - self.committed - 1;
        if index > self.pending.len() as u64 {
            return Err(Failure::Gap);
        }
        if let Some(old) = self.pending.get(index as usize) {
            return if *old == input {
                Ok(Offer::Pending)
            } else {
                Err(Failure::Conflict)
            };
        }
        if self.pending.len() == N {
            return Err(Failure::Full);
        }
        self.pending.push_back(input);
        Ok(Offer::Staged)
    }
    pub fn front(&self) -> Option<(u64, &M)> {
        self.pending.front().map(|m| (self.committed + 1, m))
    }
    /// Apply only on a staged copy. On an uncertain storage result reconcile
    /// the durable key before processing another input.
    pub fn settle(&mut self, id: u64, reply: R) -> Result<(), Failure> {
        if self.front().map(|(seq, _)| seq) != Some(id) {
            return Err(Failure::OutOfOrder);
        }
        let input = self.pending.pop_front().expect("validated head");
        if self.history.len() == N {
            self.history.pop_front();
        }
        self.history.push_back((input, reply));
        self.committed = id;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type Q = Inbox<i64, i64, 3>;
    #[test]
    fn reject_before_mutation() {
        let mut q = Q::restore(0, vec![4, 5, 6], vec![]).unwrap();
        let before = q.clone();
        assert_eq!(q.offer(0, 4), Err(Failure::Invalid));
        assert_eq!(q.offer(1, 4), Ok(Offer::Pending));
        assert_eq!(q.offer(2, 7), Err(Failure::Conflict));
        assert_eq!(q.offer(4, 7), Err(Failure::Full));
        assert_eq!(q.offer(5, 8), Err(Failure::Gap));
        assert_eq!(q.settle(2, 9), Err(Failure::OutOfOrder));
        assert_eq!(q, before);
    }
    #[test]
    fn restore_after_every_turn_and_expire_without_reexecution() {
        let mut q = Q::restore(0, vec![], vec![]).unwrap();
        for i in 1..=1000 {
            assert_eq!(q.offer(i, i as i64), Ok(Offer::Staged));
            let before = q.clone();
            let mut staged = q.clone();
            staged.settle(i, -(i as i64)).unwrap();
            assert_eq!(q, before);
            q = Q::restore(i, staged.pending.into(), staged.history.into()).unwrap();
            for id in i.saturating_sub(2).max(1)..=i {
                assert_eq!(q.offer(id, id as i64), Ok(Offer::Replay(&-(id as i64))));
                assert_eq!(q.offer(id, 0), Err(Failure::Conflict));
            }
            if i > 3 {
                assert_eq!(q.offer(i - 3, 0), Err(Failure::Expired))
            }
            assert!(q.front().is_none());
        }
    }
    #[test]
    fn terminal_id_and_invalid_recovery() {
        assert_eq!(Q::restore(1, vec![], vec![]), Err(Failure::Invalid));
        assert_eq!(Q::restore(0, vec![0; 4], vec![]), Err(Failure::Invalid));
        assert_eq!(
            Q::restore(u64::MAX, vec![0], vec![(0, 0); 3]),
            Err(Failure::Exhausted)
        );
        let mut q = Q::restore(u64::MAX - 1, vec![1], vec![(0, 0); 3]).unwrap();
        q.settle(u64::MAX, 42).unwrap();
        assert_eq!(q.offer(u64::MAX, 1), Ok(Offer::Replay(&42)));
        assert_eq!(q.offer(1, 1), Err(Failure::Expired));
        assert_eq!(q.front(), None);
    }
}

/// Single-use local recovery guard for a dedicated, trusted Unix directory.
/// Requires cooperating writers, immutable files, no pruning, and the
/// one-turn-per-incarnation convention. Keep it alive through publication.
/// This does not authorize distributed activation or detect suffix rollback.
#[cfg(unix)]
pub mod local {
    use std::{
        fs::{self, File},
        io::{self, ErrorKind::InvalidData, Read},
        path::Path,
    };
    #[derive(Debug)]
    pub struct Recovery {
        _lock: File,
        sequence: u64,
        bytes: Vec<u8>,
    }
    impl Recovery {
        /// Supervisor I/O only. Do not call from a scheduler worker.
        pub fn open(root: &Path, actor: u64, max_bytes: usize) -> io::Result<Self> {
            if actor == 0 || !(1..=65_536).contains(&max_bytes) {
                return Err(InvalidData.into());
            }
            let dir = File::open(root)?;
            dir.try_lock().map_err(io::Error::from)?;
            let (mut count, mut sequence) = (0_u64, 0_u64);
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    return Err(InvalidData.into());
                }
                let name = entry.file_name().into_string().map_err(|_| InvalidData)?;
                let n = name
                    .strip_suffix(".snapshot")
                    .and_then(|s| s.rsplit('-').next())
                    .and_then(|n| n.parse::<u64>().ok())
                    .ok_or(InvalidData)?;
                if n == 0 || name != format!("{actor}-{n}-{n}.snapshot") {
                    return Err(InvalidData.into());
                }
                count = count.checked_add(1).ok_or(InvalidData)?;
                sequence = sequence.max(n);
            }
            // Unique canonical positive names imply coverage iff count == max.
            if sequence != count {
                return Err(InvalidData.into());
            }
            let mut bytes = Vec::new();
            if sequence != 0 {
                let path = root.join(format!("{actor}-{sequence}-{sequence}.snapshot"));
                File::open(path)?
                    .take(max_bytes as u64 + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.is_empty() || bytes.len() > max_bytes {
                    return Err(InvalidData.into());
                }
                // Re-establish directory durability if a prior writer exited
                // after linking its synced file but before directory sync.
                dir.sync_all()?;
            }
            Ok(Self {
                _lock: dir,
                sequence,
                bytes,
            })
        }
        pub fn sequence(&self) -> u64 {
            self.sequence
        }
        pub fn bytes(&self) -> &[u8] {
            &self.bytes
        }
    }
    #[test]
    fn excludes_second_owner_and_rejects_incomplete_publication() {
        let dir = std::env::temp_dir().join(format!(
            "atto-inbox-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let open = || Recovery::open(&dir, 17, 3);
        let guard = open().unwrap();
        assert_eq!(guard.sequence(), 0);
        assert_eq!(open().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(guard);
        fs::write(dir.join("17-2-2.snapshot"), b"two").unwrap();
        assert_eq!(open().unwrap_err().kind(), InvalidData);
        fs::write(dir.join("17-1-1.snapshot"), b"one").unwrap();
        assert_eq!(open().unwrap().bytes(), b"two");
        fs::write(dir.join(".17-3-3.pending"), b"x").unwrap();
        assert_eq!(open().unwrap_err().kind(), InvalidData);
        fs::remove_dir_all(dir).unwrap();
    }
}
