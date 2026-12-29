//! Backend storage for a uniquely borrowed actor slab. The owner token and
//! region key never leave this module. Guest lowering must enforce the same
//! exclusive access and cleanup rules before using this adapter.
#![allow(dead_code)]
use crate::slab_owned_bytes::{Domain, Fault, RegionKey, SlabOwnedBytes};

pub(crate) struct Builder<'a> {
    text: Text<'a>,
    capacity: usize,
    limit: usize,
}

// A frozen value keeps the same allocator and reclamation obligation.
pub(crate) struct Text<'a> {
    pool: &'a mut SlabOwnedBytes,
    owner: Domain,
    key: Option<RegionKey>,
    used: usize,
}

impl Text<'_> {
    pub(crate) fn as_str(&self) -> Result<&str, Fault> {
        let Some(key) = self.key else { return Ok("") };
        let bytes = self.pool.view(self.owner, key, self.used)?;
        std::str::from_utf8(bytes).map_err(|_| Fault::Bounds)
    }
}

impl Drop for Text<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.pool
                .retire(self.owner, key)
                .expect("exclusive slab region must remain live");
        }
    }
}

impl<'a> Builder<'a> {
    pub(crate) fn new(
        pool: &'a mut SlabOwnedBytes,
        owner: Domain,
        initial: usize,
        limit: usize,
    ) -> Result<Self, Fault> {
        pool.owner(owner)?;
        if initial > limit || limit > i64::MAX as usize {
            return Err(Fault::Bounds);
        }
        let key = if initial == 0 {
            None
        } else {
            Some(pool.allocate(owner, initial)?)
        };
        Ok(Self {
            text: Text {
                pool,
                owner,
                key,
                used: 0,
            },
            capacity: initial,
            limit,
        })
    }

    pub(crate) fn reserve(&mut self, additional: usize, exact: bool) -> Result<(), Fault> {
        let text = &mut self.text;
        if additional > self.limit - text.used {
            return Err(Fault::Quota);
        }
        let needed = text.used + additional;
        if needed <= self.capacity {
            return Ok(());
        }
        let target = if exact {
            needed
        } else {
            self.capacity.saturating_mul(2).min(self.limit).max(needed)
        };
        let key = match text.key {
            Some(key) => text.pool.grow(text.owner, key, text.used, target)?,
            None => text.pool.allocate(text.owner, target)?,
        };
        text.key = Some(key);
        self.capacity = target;
        Ok(())
    }

    pub(crate) fn append(&mut self, value: &str) -> Result<(), Fault> {
        if value.is_empty() {
            return Ok(());
        }
        self.reserve(value.len(), false)?;
        let text = &mut self.text;
        text.pool.write_slice(
            text.owner,
            text.key.ok_or(Fault::Bounds)?,
            text.used,
            value.as_bytes(),
        )?;
        text.used += value.len();
        Ok(())
    }

    pub(crate) fn append_utf8(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        if bytes.len() > self.limit - self.text.used {
            return Err(Fault::Quota);
        }
        self.append(std::str::from_utf8(bytes).map_err(|_| Fault::Bounds)?)
    }

    pub(crate) fn append_scalar(&mut self, value: u32) -> Result<(), Fault> {
        let scalar = char::from_u32(value).ok_or(Fault::Bounds)?;
        self.append(scalar.encode_utf8(&mut [0; 4]))
    }

    pub(crate) fn append_int(&mut self, value: i64) -> Result<(), Fault> {
        let mut digits = [0u8; 20];
        let mut i = digits.len();
        let mut remaining = value.unsigned_abs();
        loop {
            i -= 1;
            digits[i] = b'0' + (remaining % 10) as u8;
            remaining /= 10;
            if remaining == 0 {
                break;
            }
        }
        if value < 0 {
            i -= 1;
            digits[i] = b'-';
        }
        self.append_utf8(&digits[i..])
    }

    pub(crate) fn shrink_to_fit(&mut self) -> Result<(), Fault> {
        let text = &mut self.text;
        if self.capacity == text.used {
            return Ok(());
        }
        let key = text.key.ok_or(Fault::Bounds)?;
        text.key = if text.used == 0 {
            text.pool.retire(text.owner, key)?;
            None
        } else {
            Some(
                text.pool
                    .resize_inner(text.owner, key, text.used, text.used, false)?,
            )
        };
        self.capacity = text.used;
        Ok(())
    }

    pub(crate) fn clear(&mut self) {
        self.text.used = 0;
    }
    pub(crate) fn as_str(&self) -> Result<&str, Fault> {
        self.text.as_str()
    }
    pub(crate) fn freeze(self) -> Text<'a> {
        self.text
    }
}

impl SlabOwnedBytes {
    fn write_slice(
        &mut self,
        caller: Domain,
        key: RegionKey,
        offset: usize,
        bytes: &[u8],
    ) -> Result<(), Fault> {
        let (_, entry) = self.entry(caller, key)?;
        if offset > entry.capacity || bytes.len() > entry.capacity - offset {
            return Err(Fault::Bounds);
        }
        let location = self
            .heap
            .resolve_handle(entry.handle)
            .map_err(Fault::Heap)?;
        self.heap
            .bytes_mut(location, entry.capacity)
            .map_err(Fault::Heap)?[offset..offset + bytes.len()]
            .copy_from_slice(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor_slab_heap::Config;
    const A: Domain = Domain {
        tenant: 1,
        actor: 2,
        incarnation: 3,
        epoch: 4,
    };
    const B: Domain = Domain { epoch: 5, ..A };
    fn pool(limit: usize) -> SlabOwnedBytes {
        let mut c = Config::new(65536, 65536);
        c.handle_capacity = 8;
        c.commit_granule = 4096;
        SlabOwnedBytes::new(A, c, limit).unwrap()
    }
    #[test]
    fn multibyte_append_freeze_and_retire() {
        let mut p = pool(128);
        {
            let mut b = Builder::new(&mut p, A, 0, 64).unwrap();
            b.reserve(6, true).unwrap();
            b.append("é").unwrap();
            b.append_utf8("😀".as_bytes()).unwrap();
            assert_eq!(b.capacity, 6);
            let old = b.text.key.unwrap();
            b.append("\0").unwrap();
            assert_eq!(b.capacity, 12);
            assert_eq!(b.text.pool.view(A, old, 1), Err(Fault::Stale));
            let ptr = b.as_str().unwrap().as_ptr();
            let text = b.freeze();
            assert_eq!(text.as_str().unwrap(), "é😀\0");
            assert_eq!(text.as_str().unwrap().as_ptr(), ptr);
            assert_eq!(text.pool.charged, 12);
        }
        assert_eq!(p.charged, 0);
        assert_eq!(p.stats().live_block_bytes, 0);
    }
    #[test]
    fn transient_quota_and_reuse() {
        let mut p = pool(11);
        let mut b = Builder::new(&mut p, A, 4, 8).unwrap();
        b.append("abcd").unwrap();
        assert_eq!(b.append("e"), Err(Fault::Quota));
        assert_eq!(b.reserve(usize::MAX, true), Err(Fault::Quota));
        assert_eq!(b.as_str().unwrap(), "abcd");
        b.clear();
        assert_eq!(b.append_utf8(&[0xed, 0xa0, 0x80]), Err(Fault::Bounds));
        assert_eq!(b.as_str().unwrap(), "");
        b.append("z").unwrap();
        assert_eq!(b.freeze().as_str().unwrap(), "z");
        assert_eq!(p.charged, 0);
    }
    #[test]
    fn checked_bulk_write_and_stale_key() {
        let mut p = pool(64);
        assert!(matches!(Builder::new(&mut p, B, 0, 4), Err(Fault::Owner)));
        let key = p.allocate(A, 4).unwrap();
        p.write_slice(A, key, 0, b"abcd").unwrap();
        assert_eq!(p.write_slice(A, key, usize::MAX, b"e"), Err(Fault::Bounds));
        assert_eq!(p.write_slice(A, key, 3, b"xy"), Err(Fault::Bounds));
        assert_eq!(p.write_slice(B, key, 0, b"x"), Err(Fault::Owner));
        assert_eq!(p.view(A, key, 4).unwrap(), b"abcd");
        p.retire(A, key).unwrap();
        assert_eq!(p.write_slice(A, key, 0, b"x"), Err(Fault::Stale));
    }

    #[test]
    fn scalar_decimal_and_compaction() {
        let mut p = pool(96);
        let mut b = Builder::new(&mut p, A, 0, 32).unwrap();
        b.reserve(6, true).unwrap();
        b.append("é").unwrap();
        b.append_scalar(128512).unwrap();
        assert_eq!(b.as_str().unwrap(), "é😀");
        assert_eq!(b.append_scalar(0xd800), Err(Fault::Bounds));
        b.clear();
        b.append_int(-42).unwrap();
        b.shrink_to_fit().unwrap();
        assert_eq!(b.capacity, 3);
        assert_eq!(b.as_str().unwrap(), "-42");
        for n in [i64::MIN, 0, i64::MAX] {
            b.clear();
            b.append_int(n).unwrap();
            assert_eq!(b.as_str().unwrap(), n.to_string());
        }
        b.clear();
        b.shrink_to_fit().unwrap();
        assert_eq!(b.text.pool.charged, 0);
        b.append("again").unwrap();
        assert_eq!(b.freeze().as_str().unwrap(), "again");
    }

    #[test]
    fn failed_shrink_preserves_text_and_unwind_retires_owner() {
        let mut p = pool(8);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut b = Builder::new(&mut p, A, 8, 8).unwrap();
            b.append("ok").unwrap();
            let err = b.shrink_to_fit();
            let valid = err == Err(Fault::Quota) && b.capacity == 8 && b.as_str() == Ok("ok");
            if valid {
                std::panic::panic_any(42u32);
            }
        }));
        assert_eq!(result.unwrap_err().downcast_ref::<u32>(), Some(&42));
        assert_eq!(p.charged, 0);
        assert_eq!(p.stats().live_block_bytes, 0);
    }
}
