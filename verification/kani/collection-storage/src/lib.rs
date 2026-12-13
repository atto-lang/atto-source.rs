//! Kani checks the actual source module, not a copy of its implementation.
#![cfg(kani)]
#[path = "../../../../src/collection_storage_placement.rs"]
mod placement;
use placement::{Facts,Lifetime,Storage,Error,plan,heap32_cell_span};

#[kani::proof]
fn placement_equivalence() {
    let len:u64 = kani::any();
    let static_len = if kani::any::<bool>() { Some(kani::any::<u64>()) } else { None };
    let lifetime = match kani::any::<u8>() % 4 {
        0 => Lifetime::Frame, 1 => Lifetime::OwnerRegion,
        2 => Lifetime::DestinationRegion, _ => Lifetime::Unknown,
    };
    let ownership_proved = kani::any::<bool>();
    let identity_observable = kani::any::<bool>();
    let stack_remaining:u64 = kani::any();
    let heap_remaining:u64 = kani::any();
    let f = Facts { static_len,len,lifetime,ownership_proved,identity_observable,stack_remaining,heap_remaining };
    let wide = (len as u128) * 8;
    let expected = if len == 0 || matches!(static_len, Some(n) if n != len) {
        Err(Error::InvalidLength)
    } else if !ownership_proved {
        Err(Error::MissingOwnershipProof)
    } else if lifetime == Lifetime::Unknown {
        Err(Error::UnknownLifetime)
    } else if wide > u64::MAX as u128 {
        Err(Error::Overflow)
    } else if static_len == Some(len) && lifetime == Lifetime::Frame
        && !identity_observable && wide <= stack_remaining as u128 {
        Ok(Storage::Stack { bytes: wide as u64 })
    } else if wide > heap_remaining as u128 || wide > 4294967288 {
        Err(Error::HeapBudget)
    } else {
        Ok(Storage::Heap32 { bytes: wide as u64 })
    };
    assert_eq!(plan(f), expected);
}

#[kani::proof]
fn span_equivalence() {
    let cap:u64 = kani::any();
    let start:u32 = kani::any();
    let extent:u64 = kani::any();
    let len:u64 = kani::any();
    let idx:i64 = kani::any();
    let b = start as u128;
    let c = cap as u128;
    let size = len as u128 * 8;
    let expected = if c > 4294967296 || b == 0 || b % 8 != 0 || b >= c {
        Err(Error::InvalidRegion)
    } else if size > u64::MAX as u128 {
        Err(Error::Overflow)
    } else if len == 0 || size > extent as u128 || b + extent as u128 > c {
        Err(Error::InvalidExtent)
    } else if idx < 0 || idx as u128 >= len as u128 {
        Err(Error::IndexOutOfBounds)
    } else {
        let offset = b + (idx as u128) * 8;
        let end = offset + 8;
        assert!(end <= b + size && end <= c);
        assert!(offset <= u32::MAX as u128);
        Ok((offset as u32,end as u64))
    };
    assert_eq!(heap32_cell_span(cap,start,extent,len,idx),expected);
}
