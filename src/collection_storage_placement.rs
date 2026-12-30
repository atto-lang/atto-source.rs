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


// Strict candidate admission. Keep the older arithmetic pilot intact until its
// callers carry typed destination and allocation-effect witnesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StrictKind { Inline, Dynamic }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StrictPlacement {
    Frame { bytes: u64 },
    ProvidedInline { bytes: u64 },
    EmptySentinel,
    NewBacking { bytes: u64 },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StrictError {
    InvalidLength, UnknownLifetime, MissingOwnership, Overflow,
    MissingInlineExtent, NoInlineDestination, AllocationDenied, MissingRegion, HeapBudget,
}
#[derive(Clone, Copy, Debug)]
pub struct StrictFacts {
    pub kind: StrictKind,
    pub facts: Facts,
    /// Trusted lowering facts, not guest-supplied booleans in a runtime API.
    pub provided_inline: Option<u64>,
    pub region_proved: bool,
    pub allocation_allowed: bool,
}
/// Pure candidate policy. No allocation, reference issuance, lifetime inference
/// or MIR integration. Provided destinations are already admitted and charged.
pub fn plan_strict(s: StrictFacts) -> Result<StrictPlacement, StrictError> {
    let f = s.facts;
    if f.static_len.is_some_and(|n| n != f.len) { return Err(StrictError::InvalidLength); }
    if !f.ownership_proved { return Err(StrictError::MissingOwnership); }
    if f.lifetime == Lifetime::Unknown { return Err(StrictError::UnknownLifetime); }
    let bytes = f.len.checked_mul(WORD).ok_or(StrictError::Overflow)?;
    match s.kind {
        StrictKind::Inline => {
            if f.static_len.is_none() { return Err(StrictError::MissingInlineExtent); }
            if f.lifetime == Lifetime::Frame && !f.identity_observable && bytes <= f.stack_remaining {
                return Ok(StrictPlacement::Frame { bytes });
            }
            if s.provided_inline.is_some_and(|n| bytes <= n) {
                return Ok(StrictPlacement::ProvidedInline { bytes });
            }
            Err(StrictError::NoInlineDestination)
        }
        StrictKind::Dynamic => {
            if bytes == 0 { return Ok(StrictPlacement::EmptySentinel); }
            if !s.allocation_allowed { return Err(StrictError::AllocationDenied); }
            if !s.region_proved { return Err(StrictError::MissingRegion); }
            if bytes > f.heap_remaining || bytes > OFFSET32_END - WORD {
                return Err(StrictError::HeapBudget);
            }
            Ok(StrictPlacement::NewBacking { bytes })
        }
    }
}
#[cfg(test)]
mod strict_tests {
    use super::*;
    #[test]
    fn strict_matrix() {
        let mut cases = 0;
        for kind in [StrictKind::Inline, StrictKind::Dynamic] {
            for len in [0,1,2,8,536870911,536870912,u64::MAX] {
                for known in [false,true] {
                    for lifetime in [Lifetime::Frame,Lifetime::OwnerRegion,Lifetime::DestinationRegion,Lifetime::Unknown] {
                        for ownership_proved in [false,true] {
                            for identity_observable in [false,true] {
                                for stack_remaining in [0,8,64] {
                                    for heap_remaining in [0,8,64,OFFSET32_END] {
                                        for provided_inline in [None,Some(0),Some(8),Some(64)] {
                                            for region_proved in [false,true] {
                                                for allocation_allowed in [false,true] {
                                                    let f=Facts{static_len:known.then_some(len),len,lifetime,ownership_proved,identity_observable,stack_remaining,heap_remaining};
                                                    let s=StrictFacts{kind,facts:f,provided_inline,region_proved,allocation_allowed};
                                                    // Independent widened arithmetic and ordered eligibility table.
                                                    let wide = u128::from(len)*8;
                                                    let got = plan_strict(s);
                                                    let expected = if !ownership_proved { Err(StrictError::MissingOwnership) }
                                                    else if lifetime==Lifetime::Unknown {Err(StrictError::UnknownLifetime)}
                                                    else if wide>u128::from(u64::MAX) {Err(StrictError::Overflow)}
                                                    else {
                                                        let b=wide as u64;
                                                        let options = [
                                                            (kind==StrictKind::Inline&&known&&lifetime==Lifetime::Frame&&!identity_observable&&wide<=u128::from(stack_remaining),StrictPlacement::Frame{bytes:b}),
                                                            (kind==StrictKind::Inline&&known&&provided_inline.is_some_and(|n|wide<=u128::from(n)),StrictPlacement::ProvidedInline{bytes:b}),
                                                            (kind==StrictKind::Dynamic&&len==0,StrictPlacement::EmptySentinel),
                                                            (kind==StrictKind::Dynamic&&len!=0&&allocation_allowed&&region_proved&&wide<=u128::from(heap_remaining)&&wide<=u128::from(OFFSET32_END-WORD),StrictPlacement::NewBacking{bytes:b}),
                                                        ];
                                                        if let Some((_,out))=options.into_iter().find(|(yes,_)|*yes){Ok(out)}
                                                        else if kind==StrictKind::Inline {if known {Err(StrictError::NoInlineDestination)} else {Err(StrictError::MissingInlineExtent)}}
                                                        else if !allocation_allowed {Err(StrictError::AllocationDenied)}
                                                        else if !region_proved {Err(StrictError::MissingRegion)}
                                                        else {Err(StrictError::HeapBudget)}
                                                    };
                                                    assert_eq!(got,expected);
                                                    if let Ok(StrictPlacement::NewBacking{..})=got {assert!(allocation_allowed&&region_proved&&kind==StrictKind::Dynamic);}
                                                    cases+=1;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cases,86016);
        println!("STRICT_PLACEMENT_PASS cases={cases}");
    }
    #[test]
    fn mismatched_extent_and_noalloc_controls() {
        let f=Facts{static_len:Some(1),len:2,lifetime:Lifetime::OwnerRegion,ownership_proved:true,identity_observable:false,stack_remaining:0,heap_remaining:64};
        let mut s=StrictFacts{kind:StrictKind::Inline,facts:f,provided_inline:None,region_proved:true,allocation_allowed:true};
        assert_eq!(plan_strict(s),Err(StrictError::InvalidLength));
        s.facts.static_len=Some(2);
        assert_eq!(plan_strict(s),Err(StrictError::NoInlineDestination));
        s.provided_inline=Some(16);s.allocation_allowed=false;
        assert_eq!(plan_strict(s),Ok(StrictPlacement::ProvidedInline{bytes:16}));
        s.kind=StrictKind::Dynamic;
        assert_eq!(plan_strict(s),Err(StrictError::AllocationDenied));
        s.allocation_allowed=true;s.region_proved=false;
        assert_eq!(plan_strict(s),Err(StrictError::MissingRegion));
        s.region_proved=true;
        assert_eq!(plan_strict(s),Ok(StrictPlacement::NewBacking{bytes:16}));
        println!("STRICT_PLACEMENT_CONTROLS_PASS cases=6");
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
