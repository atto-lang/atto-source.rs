//! Bounded scalar-sequence slot admission plan for future typed guest lowering.
//! Host-side helper only; this does not enable indexed source syntax or an error ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexDenial {
    UnsupportedLength,
    OutOfBounds,
}

/// Validate the original signed i64 before narrowing. No allocation or mutation.
pub fn checked_slot(index: i64, len: usize) -> Result<u8, IndexDenial> {
    if !(1..=16).contains(&len) {
        return Err(IndexDenial::UnsupportedLength);
    }
    if index < 0 || index >= len as i64 {
        return Err(IndexDenial::OutOfBounds);
    }
    Ok(index as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_bounded_lengths_and_signed_boundary_controls() {
        let indices = [i64::MIN, -4294967296, -256, -1, 0, 1, 15, 16,
                       255, 256, 2147483648, 4294967296, i64::MAX];
        for len in 0..=17 {
            for index in indices.into_iter().chain(-32..=32) {
                let expected = if !(1..=16).contains(&len) {
                    Err(IndexDenial::UnsupportedLength)
                } else if (0..len as i64).contains(&index) {
                    Ok(index as u8)
                } else {
                    Err(IndexDenial::OutOfBounds)
                };
                assert_eq!(checked_slot(index, len), expected);
            }
        }
        assert_eq!(checked_slot(0, usize::MAX), Err(IndexDenial::UnsupportedLength));
    }

    #[test]
    fn checked_write_preserves_all_other_slots_and_rejected_state() {
        for len in 1..=16 {
            let initial: Vec<i64> = (0..len as i64).collect();
            for index in (-2..=18).chain([-4294967296, 4294967296, i64::MIN, i64::MAX]) {
                let mut after = initial.clone();
                let decision = checked_slot(index, len);
                if let Ok(slot) = decision { after[slot as usize] = -42; }
                for (j, value) in after.iter().enumerate() {
                    assert_eq!(*value, if index == j as i64 && decision.is_ok() {
                        -42
                    } else { initial[j] });
                }
            }
        }
    }
}
