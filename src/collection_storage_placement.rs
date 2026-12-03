//! Candidate storage admission for plain i64 sequences. Pure arithmetic only:
//! no allocation, pointer creation, capability authentication or MIR inference.
//! Distinguish direct byte Offset32 from the scaled compressed reference codec.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidLength, Overflow, MissingOwnershipProof, UnknownLifetime,
    StackBudget, HeapBudget, InvalidRegion, IndexOutOfBounds, InvalidExtent,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifetime {
    /// Proven confined to its current bounded activation; no surviving loan.
    Frame,
    /// Proven to survive in the same owner region (including suspension).
    OwnerRegion,
    /// Transfer, return or capture requiring a destination ownership proof.
    DestinationRegion,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Storage {
    Stack { bytes: u64 },
    /// Reservation request only. Actual allocator owns offsets and metadata.
    Heap32 { bytes: u64 },
}
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// None means runtime length; no speculative stack promotion.
    pub static_len: Option<u64>,
    pub len: u64,
    pub lifetime: Lifetime,
    pub ownership_proved: bool,
    pub identity_observable: bool,
    /// Already-accounted remaining frame budget (not a per-object threshold).
    pub stack_remaining: u64,
    /// Admitted owner/destination region capacity remaining, not a promise
    /// that contiguous space is available or slab rounding will fit.
    pub heap_remaining: u64,
}
pub const WORD: u64 = 8;
/// Raw byte offset ABI with zero reserved. End-exclusive may equal 2^32;
/// actual configured region and native address width can be smaller.
pub const OFFSET32_END: u64 = 1u64 << 32;

pub fn plan(f: Facts) -> Result<Storage, Error> {
    if f.len == 0 || f.static_len.is_some_and(|n| n != f.len) {
        return Err(Error::InvalidLength);
    }
    if !f.ownership_proved { return Err(Error::MissingOwnershipProof); }
    if f.lifetime == Lifetime::Unknown { return Err(Error::UnknownLifetime); }
    let bytes = f.len.checked_mul(WORD).ok_or(Error::Overflow)?;
    if f.static_len.is_some() && f.lifetime == Lifetime::Frame
        && !f.identity_observable && bytes <= f.stack_remaining {
        return Ok(Storage::Stack { bytes });
    }
    // Not a host-heap fallback: either reserve in the proven region or deny.
    // At least the first 8 bytes are reserved in this raw-offset profile.
    if bytes > f.heap_remaining || bytes > OFFSET32_END - WORD {
        return Err(Error::HeapBudget);
    }
    Ok(Storage::Heap32 { bytes })
}

/// Physical byte-span arithmetic for a validated live allocation.
/// Allocation origin/owner/epoch/loan authority must be established by
/// the caller before this function; a raw offset is never authority.
/// No narrowing before full-width index and allocation-extent checks.
pub fn heap32_cell_span(
    region_len: u64, allocation_start: u32, allocation_len: u64,
    logical_len: u64, index: i64,
) -> Result<(u32, u64), Error> {
    let start = u64::from(allocation_start);
    if region_len > OFFSET32_END || start == 0 || start % WORD != 0
        || start >= region_len {
        return Err(Error::InvalidRegion);
    }
    let bytes = logical_len.checked_mul(WORD).ok_or(Error::Overflow)?;
    if logical_len == 0 || bytes > allocation_len || allocation_len > region_len - start {
        return Err(Error::InvalidExtent);
    }
    if index < 0 || (index as u64) >= logical_len { return Err(Error::IndexOutOfBounds); }
    let delta = (index as u64).checked_mul(WORD).ok_or(Error::Overflow)?;
    let offset = start.checked_add(delta).ok_or(Error::Overflow)?;
    let end = offset.checked_add(WORD).ok_or(Error::Overflow)?;
    if end > start + bytes || end > region_len { return Err(Error::InvalidExtent); }
    Ok((u32::try_from(offset).map_err(|_| Error::Overflow)?, end))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_matrix() {
        let mut checks=0;
        for len in 1..=32 {
            for known in [false,true] { for lifetime in [Lifetime::Frame,Lifetime::OwnerRegion,Lifetime::DestinationRegion,Lifetime::Unknown] {
                for proof in [false,true] { for identity in [false,true] {
                    for stack in [0,8,64,256] { for heap in [0,8,64,256] {
                        let f=Facts{static_len:known.then_some(len),len,lifetime,ownership_proved:proof,identity_observable:identity,stack_remaining:stack,heap_remaining:heap};
                        let expected=if !proof {Err(Error::MissingOwnershipProof)}
                        else if lifetime==Lifetime::Unknown {Err(Error::UnknownLifetime)}
                        else if known&&lifetime==Lifetime::Frame&&!identity&&len*8<=stack {Ok(Storage::Stack{bytes:len*8})}
                        else if len*8<=heap {Ok(Storage::Heap32{bytes:len*8})}
                        else {Err(Error::HeapBudget)};
                        assert_eq!(plan(f),expected);checks+=1;
                    }}
                }}
            }}
        }
        assert_eq!(checks,16_384);
        println!("STACK_HEAP32_PLACEMENT_PASS cases={checks}");
    }
    #[test]
    fn full_width_span_matrix() {
        let mut checks=0;
        let wide=[i64::MIN,-4294967296,-1,0,1,2,15,16,2147483648,4294967296,i64::MAX];
        for cap in [8,16,128,256,OFFSET32_END-1,OFFSET32_END] {
            for start in [0,1,8,16,120,u32::MAX-15,u32::MAX-7,u32::MAX] {
                for len in 1..=16 {
                    for index in (-20..=20).chain(wide) {
                        let actual=heap32_cell_span(cap,start,len*8,len,index);
                        let start128=u128::from(start);
                        let size=u128::from(len)*8;
                        let valid=start!=0&&start%8==0&&start128+size<=u128::from(cap)
                            &&index>=0&&(index as u128)<u128::from(len);
                        if valid {
                            let offset=start128+(index as u128)*8;
                            assert_eq!(actual,Ok((offset as u32,(offset+8) as u64)));
                        } else { assert!(actual.is_err()); }
                        checks+=1;
                    }
                }
            }
        }
        assert_eq!(checks,39_936);
        assert_eq!(heap32_cell_span(OFFSET32_END,u32::MAX-7,8,1,0),Ok((u32::MAX-7,OFFSET32_END)));
        assert!(heap32_cell_span(OFFSET32_END+1,8,8,1,0).is_err());
        assert!(heap32_cell_span(128,8,8,2,0).is_err());
        assert!(heap32_cell_span(128,8,120,u64::MAX,0).is_err());
        println!("STACK_HEAP32_SPAN_PASS cases={checks} extra=4");
    }
}

#[cfg(test)]
mod widened_offset_oracle {
    #[test]
    fn raw_offset32_widened_boundary_oracle() {
        use super::heap32_cell_span;
        let mut n=0u64;
        for region in [0u64,1,8,9,16,64,0x7fff_ffff,0x8000_0000,0xffff_ffff,1u64<<32,(1u64<<32)+1,u64::MAX] {
            for start in [0u32,1,7,8,16,0x7fff_fff8,0x8000_0000,0xffff_fff0,0xffff_fff8,0xffff_ffff] {
                for extent in [0u64,1,7,8,9,16,64,0xffff_ffff,1u64<<32,u64::MAX] {
                    for len in [0u64,1,2,3,8,0x1fff_ffff,0x2000_0000,u64::MAX] {
                        for idx in [i64::MIN,-1,0,1,2,7,8,0x1fff_fffe,0x1fff_ffff,0x8000_0000,i64::MAX] {
                            let s=start as u128;let r=region as u128;let bytes=(len as u128)*8;
                            let valid=r<=1u128<<32 && s!=0 && s%8==0 && s<r && len!=0 && bytes<=extent as u128 && s+(extent as u128)<=r && idx>=0 && (idx as u128)<len as u128;
                            let want=if valid {let off=s+(idx as u128)*8;Some((off as u32,(off+8) as u64))}else{None};
                            assert_eq!(heap32_cell_span(region,start,extent,len,idx).ok(),want,"region={region} start={start} extent={extent} len={len} idx={idx}");
                            n+=1;
                        }
                    }
                }
            }
        }
        assert_eq!(n,105600);
        println!("RAW_OFFSET32_WIDENED_PASS cases={n}");
    }
    
}
