//! Checked *planning only* for physical AoS/SoA/AoSoA scalar record storage.
//!
//! This is not a Wasm allocator, compiled-guest ABI, object graph inversion, or
//! authorization to lower Array<T>. An emitter must independently establish
//! a resolved nominal field schema, ownership and address-space capabilities.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Aos,
    Soa,
    Aosoa(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScalarField {
    pub size: u64,
    pub align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Validated, immutable physical layout descriptor. Read-only accessors
/// preserve the construction invariant without allocating or copying vectors.
///
/// ```
/// use atto_compiler::collection_layout_plan::{Plan, ScalarField, Storage};
/// let p = Plan::new(Storage::Aos, vec![ScalarField { size: 8, align: 8 }], 2).unwrap();
/// assert_eq!(p.total_bytes(), 16);
/// assert_eq!(p.fields().len(), 1);
/// assert_eq!(p.offset(1, 0), Some(8));
/// ```
///
/// ```compile_fail,E0616
/// use atto_compiler::collection_layout_plan::{Plan, ScalarField, Storage};
/// let mut p = Plan::new(Storage::Aos, vec![ScalarField { size: 8, align: 8 }], 2).unwrap();
/// p.layout = Storage::Aosoa(0);
/// ```
///
/// ```compile_fail,E0594
/// use atto_compiler::collection_layout_plan::{Plan, ScalarField, Storage};
/// let p = Plan::new(Storage::Aos, vec![ScalarField { size: 8, align: 8 }], 2).unwrap();
/// p.field_offsets()[0] = 1;
/// ```
pub struct Plan {
    layout: Storage,
    len: u64,
    fields: Vec<ScalarField>,
    field_offsets: Vec<u64>,
    field_strides: Vec<u64>,
    /// AoS record stride or AoSoA block stride. Not applicable to SoA.
    row_or_block_stride: u64,
    total_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    InvalidField,
    InvalidBlock,
    SizeOverflow,
}

const MAX_FIELDS: usize = 256;
/// This planner intentionally enforces a 32-bit linear-memory address budget.
const MAX_BYTES: u64 = u32::MAX as u64;

fn aligned(x: u64, align: u64) -> Option<u64> {
    let addend = align.checked_sub(1)?;
    x.checked_add(addend).map(|v| v & !(align - 1))
}

impl Plan {
    pub fn layout(&self) -> Storage { self.layout }
    pub fn len(&self) -> u64 { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn fields(&self) -> &[ScalarField] { &self.fields }
    pub fn field_offsets(&self) -> &[u64] { &self.field_offsets }
    pub fn field_strides(&self) -> &[u64] { &self.field_strides }
    pub fn row_or_block_stride(&self) -> u64 { self.row_or_block_stride }
    pub fn total_bytes(&self) -> u64 { self.total_bytes }

    pub fn new(layout: Storage, fields: Vec<ScalarField>, len: u64) -> Result<Self, PlanError> {
        if fields.is_empty()
            || fields.len() > MAX_FIELDS
            || fields
                .iter()
                .any(|f| f.size == 0 || f.align == 0 || !f.align.is_power_of_two() || f.align > 4096)
        {
            return Err(PlanError::InvalidField);
        }
        let width = match layout {
            Storage::Aosoa(n) if !super::collection_layout::is_valid_aosoa_lanes(u64::from(n)) =>
                return Err(PlanError::InvalidBlock),
            Storage::Aosoa(n) => u64::from(n),
            _ => 1,
        };
        let mut offsets = Vec::with_capacity(fields.len());
        let mut strides = Vec::with_capacity(fields.len());
        let max_align = fields.iter().map(|f| f.align).max().unwrap_or(1);
        let mut cursor = 0_u64;
        let result: Result<(u64, u64), PlanError> = (|| {
            for field in &fields {
                let stride = aligned(field.size, field.align).ok_or(PlanError::SizeOverflow)?;
                cursor = aligned(cursor, field.align).ok_or(PlanError::SizeOverflow)?;
                offsets.push(cursor);
                strides.push(stride);
                let count = match layout {
                    Storage::Aos => 1,
                    Storage::Soa => len,
                    Storage::Aosoa(_) => width,
                };
                cursor = cursor
                    .checked_add(stride.checked_mul(count).ok_or(PlanError::SizeOverflow)?)
                    .ok_or(PlanError::SizeOverflow)?;
            }
            match layout {
                Storage::Aos => {
                    let row = aligned(cursor, max_align).ok_or(PlanError::SizeOverflow)?;
                    let bytes = row.checked_mul(len).ok_or(PlanError::SizeOverflow)?;
                    Ok((row, bytes))
                }
                Storage::Soa => Ok((0, cursor)),
                Storage::Aosoa(_) => {
                    let block = aligned(cursor, max_align).ok_or(PlanError::SizeOverflow)?;
                    let blocks = len / width + u64::from(len % width != 0);
                    let bytes = block.checked_mul(blocks).ok_or(PlanError::SizeOverflow)?;
                    Ok((block, bytes))
                }
            }
        })();
        let (row_or_block_stride, total_bytes) = result?;
        if total_bytes > MAX_BYTES {
            return Err(PlanError::SizeOverflow);
        }
        Ok(Self {
            layout,
            len,
            fields,
            field_offsets: offsets,
            field_strides: strides,
            row_or_block_stride,
            total_bytes,
        })
    }

    /// Returns the byte offset of an *eligible scalar field*, never a pointer.
    /// Bounds are checked against logical length, not padded block capacity.
    pub fn offset(&self, index: u64, field: usize) -> Option<u64> {
        // Plan descriptors are currently public. Do not trust a caller's
        // post-construction mutation to preserve the validated invariants.
        if index >= self.len || self.total_bytes > MAX_BYTES
            || self.fields.len() > MAX_FIELDS
            || self.field_offsets.len() != self.fields.len()
            || self.field_strides.len() != self.fields.len() {
            return None;
        }
        let descriptor = self.fields.get(field)?;
        if descriptor.size == 0 || !descriptor.align.is_power_of_two()
            || descriptor.align > 4096 {
            return None;
        }
        if *self.field_strides.get(field)? != aligned(descriptor.size, descriptor.align)? {
            return None;
        }
        let (base, lane) = match self.layout {
            Storage::Aos => (index.checked_mul(self.row_or_block_stride)?, 0),
            Storage::Soa => (0, index),
            Storage::Aosoa(n) => {
                let lanes = u64::from(n);
                if !super::collection_layout::is_valid_aosoa_lanes(lanes) {
                    return None;
                }
                (index.checked_div(lanes)?.checked_mul(self.row_or_block_stride)?, index.checked_rem(lanes)?)
            }
        };
        let offset = base
            .checked_add(*self.field_offsets.get(field)?)?
            .checked_add(lane.checked_mul(*self.field_strides.get(field)?)?)?;
        let end = offset.checked_add(descriptor.size)?;
        (offset % descriptor.align == 0 && end <= self.total_bytes).then_some(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Vec<ScalarField> {
        vec![ScalarField { size: 8, align: 8 }, ScalarField { size: 4, align: 4 }]
    }

    #[test]
    fn scalar_columns_are_nonoverlapping_and_addressable() {
        let rows = Plan::new(Storage::Aos, fields(), 5).unwrap();
        assert_eq!(rows.total_bytes, 80);
        assert_eq!(rows.offset(4, 0), Some(64));
        assert_eq!(rows.offset(4, 1), Some(72));

        let cols = Plan::new(Storage::Soa, fields(), 5).unwrap();
        assert_eq!(cols.total_bytes, 60);
        assert_eq!(cols.offset(4, 0), Some(32));
        assert_eq!(cols.offset(4, 1), Some(56));
        assert_eq!(cols.offset(5, 1), None);

        let blocks = Plan::new(Storage::Aosoa(4), fields(), 5).unwrap();
        assert_eq!(blocks.total_bytes, 96);
        assert_eq!(blocks.offset(4, 0), Some(48));
        assert_eq!(blocks.offset(4, 1), Some(80));
        assert_eq!(blocks.offset(5, 0), None); // padded lane is NOT a live element
    }


    #[test]
    fn offset_rejects_invalid_public_descriptor_without_panicking() {
        let valid = Plan::new(Storage::Aosoa(4), fields(), 5).unwrap();
        assert_eq!(valid.offset(4, 1), Some(80));
        let mut bad = valid.clone();
        bad.layout = Storage::Aosoa(0);
        assert_eq!(bad.offset(0, 0), None);
        bad.layout = Storage::Aosoa(3);
        assert_eq!(bad.offset(0, 0), None);
        bad.layout = Storage::Aosoa(1025);
        assert_eq!(bad.offset(0, 0), None);
        for width in [3, 7, 1023] {
            bad.layout = Storage::Aosoa(width);
            assert_eq!(bad.offset(0, 0), None);
        }
        let mut bad = valid.clone();
        bad.total_bytes = MAX_BYTES + 1;
        assert_eq!(bad.offset(0, 0), None);
        let mut bad = valid.clone();
        bad.field_offsets.pop();
        assert_eq!(bad.offset(0, 0), None);
        let mut bad = valid.clone();
        bad.field_strides.pop();
        assert_eq!(bad.offset(0, 0), None);
        for (size, align) in [(0, 8), (8, 0), (8, 3), (8, 8192), (u64::MAX, 8)] {
            let mut bad = valid.clone();
            bad.fields[0] = ScalarField { size, align };
            assert_eq!(bad.offset(0, 0), None);
        }
        let mut bad = valid.clone();
        bad.field_strides[0] = 0;
        assert_eq!(bad.offset(0, 0), None);
        let mut bad = valid.clone();
        bad.field_offsets[0] = 1;
        assert_eq!(bad.offset(0, 0), None);
        let mut bad = valid.clone();
        bad.row_or_block_stride = u64::MAX;
        assert_eq!(bad.offset(4, 1), None);
        assert_eq!(valid.offset(4, 1), Some(80));
    }

    #[test]
    fn every_u16_width_matches_canonical_abi_and_planner() {
        const LEGAL: [u16; 11] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024];
        for width in 0..=u16::MAX {
            let expected = LEGAL.contains(&width);
            assert_eq!(super::super::collection_layout::is_valid_aosoa_lanes(u64::from(width)), expected);
            match Plan::new(Storage::Aosoa(width), fields(), 1) {
                Ok(plan) => {
                    assert!(expected, "unexpected width {width}");
                    assert_eq!(plan.offset(0, 0), Some(0));
                    assert_eq!(plan.offset(1, 0), None);
                }
                Err(err) => {
                    assert!(!expected, "rejected width {width}: {err:?}");
                    assert_eq!(err, PlanError::InvalidBlock);
                }
            }
        }
    }

    #[test]
    fn rejects_invalid_layouts_bounds_and_overflow() {
        assert_eq!(Plan::new(Storage::Aosoa(0), fields(), 1), Err(PlanError::InvalidBlock));
        assert_eq!(Plan::new(Storage::Aosoa(1025), fields(), 1), Err(PlanError::InvalidBlock));
        for lanes in [3, 7, 1023] {
            assert_eq!(Plan::new(Storage::Aosoa(lanes), fields(), 5), Err(PlanError::InvalidBlock));
        }
        // Accepted edge widths come from the shared layout ABI contract.
        for lanes in [1, 2, 512, 1024] {
            let plan = Plan::new(Storage::Aosoa(lanes), fields(), u64::from(lanes) + 1).expect("power-of-two width must remain legal");
            assert!(plan.offset(u64::from(lanes), 0).is_some());
            assert_eq!(plan.offset(u64::from(lanes) + 1, 0), None);
        }
        assert_eq!(Plan::new(Storage::Aos, vec![], 1), Err(PlanError::InvalidField));
        assert_eq!(
            Plan::new(Storage::Aos, vec![ScalarField { size: 3, align: 3 }], 1),
            Err(PlanError::InvalidField)
        );
        assert_eq!(Plan::new(Storage::Soa, fields(), u64::MAX), Err(PlanError::SizeOverflow));
        assert_eq!(Plan::new(Storage::Aosoa(16), fields(), u64::MAX), Err(PlanError::SizeOverflow));
        assert_eq!(Plan::new(Storage::Aos, fields(), 0).unwrap().offset(0, 0), None);
    }

    #[test]
    fn all_active_scalar_cells_are_aligned_disjoint_and_in_bounds() {
        let sizes = [
            ScalarField { size: 8, align: 8 },
            ScalarField { size: 9, align: 8 },
            ScalarField { size: 1, align: 1 },
        ];
        for layout in [
            Storage::Aos, Storage::Soa, Storage::Aosoa(1),
            Storage::Aosoa(2), Storage::Aosoa(4), Storage::Aosoa(8),
            Storage::Aosoa(16),
        ] {
            for len in 0..=33_u64 {
                let plan = Plan::new(layout, sizes.to_vec(), len).unwrap();
                let mut ranges = Vec::new();
                for i in 0..len {
                    for (field_index, field) in sizes.iter().enumerate() {
                        let begin = plan.offset(i, field_index).unwrap();
                        assert_eq!(begin % field.align, 0, "{layout:?} len={len}");
                        let end = begin + field.size;
                        assert!(end <= plan.total_bytes);
                        ranges.push((begin, end));
                    }
                }
                ranges.sort_unstable();
                for adjacent in ranges.windows(2) {
                    assert!(
                        adjacent[0].1 <= adjacent[1].0,
                        "overlapping active cells: {layout:?} len={len} {adjacent:?}"
                    );
                }
                assert_eq!(plan.offset(len, 0), None);
                assert_eq!(plan.offset(0, sizes.len()), None);
            }
        }
    }

    #[test]
    fn mixed_layout_matches_sequential_address_oracle() {
        // Independent byte-by-byte padding oracle, not the planner's
        // offset/stride formulas. All arithmetic here is small by design.
        fn pad(cursor: &mut u64, align: u64) {
            while *cursor % align != 0 { *cursor += 1; }
        }
        fn cell(cursor: &mut u64, fields: &[ScalarField], len: u64,
                row: u64, field: usize, offsets: &mut [Option<u64>]) {
            let f = fields[field];
            pad(cursor, f.align);
            if row < len { offsets[row as usize * fields.len() + field] = Some(*cursor); }
            *cursor += f.size;
            pad(cursor, f.align);
        }
        let shapes = [(1,1),(3,2),(5,4),(8,8),(9,8),(2,16)];
        let layouts = [Storage::Aos, Storage::Soa, Storage::Aosoa(1),
            Storage::Aosoa(2), Storage::Aosoa(4), Storage::Aosoa(8),
            Storage::Aosoa(16), Storage::Aosoa(32)];
        let (mut cases, mut cells) = (0u64, 0u64);
        for k in 1usize..=3 {
            for schema in 0..6usize.pow(k as u32) {
                let mut code = schema;
                let fields: Vec<_> = (0..k).map(|_| {
                    let (size, align) = shapes[code % 6];
                    code /= 6;
                    ScalarField { size, align }
                }).collect();
                let max_align = fields.iter().map(|f| f.align).max().unwrap();
                for len in 0u64..=17 {
                    for layout in layouts {
                        let mut cursor = 0;
                        let mut offsets = vec![None; len as usize * k];
                        match layout {
                            Storage::Aos => for i in 0..len {
                                for j in 0..k { cell(&mut cursor,&fields,len,i,j,&mut offsets); }
                                pad(&mut cursor,max_align);
                            },
                            Storage::Soa => for j in 0..k {
                                pad(&mut cursor,fields[j].align);
                                for i in 0..len { cell(&mut cursor,&fields,len,i,j,&mut offsets); }
                            },
                            Storage::Aosoa(w) => {
                                let w = u64::from(w);
                                for b in 0..len.div_ceil(w) {
                                    for j in 0..k { for lane in 0..w {
                                        cell(&mut cursor,&fields,len,b*w+lane,j,&mut offsets);
                                    }}
                                    pad(&mut cursor,max_align);
                                }
                            }
                        }
                        let actual = Plan::new(layout, fields.clone(), len).unwrap();
                        assert_eq!(actual.total_bytes,cursor);
                        for i in 0..=len+1 { for j in 0..=k+1 {
                            let expected = if i<len && j<k { offsets[i as usize*k+j] } else { None };
                            assert_eq!(actual.offset(i,j),expected,"{layout:?} len={len} schema={schema} cell=({i},{j})");
                            if expected.is_some() { cells += 1; }
                        }}
                        assert_eq!(actual.offset(u64::MAX,0),None);
                        assert_eq!(actual.offset(0,usize::MAX),None);
                        cases+=1;
                    }
                }
            }
        }
        assert_eq!((cases,cells),(37152,888624));
        println!("MIXED_LAYOUT_PRODUCTION cases={cases} cells={cells}");
    }

    #[test]
    fn production_layout_full_width_boundary_refinement() {
        // Independent widened division/remainder reference. Never allocate
        // backing storage: only compare the planner's scalar descriptors.
        fn round(x: u128, a: u128) -> u128 {
            x / a * a + if x % a == 0 { 0 } else { a }
        }
        let sizes = [1u64, 3, 8, 4095, 4096, 4097, u32::MAX as u64 - 1,
            u32::MAX as u64, u32::MAX as u64 + 1, u64::MAX - 4095, u64::MAX];
        let lengths = [0u64, 1, 2, 3, 7, 8, 9, (u32::MAX as u64)/8,
            (u32::MAX as u64)/8+1, u32::MAX as u64 - 1, u32::MAX as u64,
            u32::MAX as u64 + 1, u64::MAX];
        let layouts = [Storage::Aos, Storage::Soa, Storage::Aosoa(1),
            Storage::Aosoa(4), Storage::Aosoa(8), Storage::Aosoa(1024)];
        let mut cases = 0;
        let mut accepted = 0;
        let mut denied = 0;
        for size in sizes {
            for align in [1u64, 2, 8, 4096] {
                for len in lengths {
                    for layout in layouts {
                        let fields = vec![ScalarField { size, align }, ScalarField { size: 3, align: 2 }];
                        let (width, count) = match layout {
                            Storage::Aos => (1u128, 1u128),
                            Storage::Soa => (1, len as u128),
                            Storage::Aosoa(w) => (w as u128, w as u128),
                        };
                        let mut cursor = 0u128;
                        let mut offsets = [0u128; 2];
                        let mut strides = [0u128; 2];
                        let mut valid = true;
                        let mut max_align = 1u128;
                        for (j, field) in fields.iter().enumerate() {
                            let a = field.align as u128;
                            max_align = max_align.max(a);
                            let stride = round(field.size as u128, a);
                            cursor = round(cursor, a);
                            offsets[j] = cursor;
                            strides[j] = stride;
                            let product = stride.checked_mul(count);
                            let next = product.and_then(|x| cursor.checked_add(x));
                            if stride > u64::MAX as u128 || cursor > u64::MAX as u128 ||
                                next.is_none_or(|x| x > u64::MAX as u128) {
                                valid = false;
                                break;
                            }
                            cursor = next.unwrap();
                        }
                        let row = if matches!(layout, Storage::Soa) { 0 } else { round(cursor, max_align) };
                        let blocks = match layout {
                            Storage::Aos => len as u128,
                            Storage::Soa => 0,
                            Storage::Aosoa(_) => (len as u128).div_ceil(width),
                        };
                        let extent = if matches!(layout, Storage::Soa) { Some(cursor) } else { row.checked_mul(blocks) };
                        valid &= row <= u64::MAX as u128 &&
                            extent.is_some_and(|v| v <= u32::MAX as u128);
                        let actual = Plan::new(layout, fields, len);
                        if !valid {
                            assert_eq!(actual, Err(PlanError::SizeOverflow), "{layout:?} size={size} align={align} len={len}");
                            denied += 1;
                        } else {
                            let plan = actual.unwrap();
                            assert_eq!(plan.total_bytes as u128, extent.unwrap());
                            assert_eq!(plan.row_or_block_stride as u128, row);
                            if len > 0 {
                                for i in [0, len / 2, len - 1] {
                                    for j in 0..2 {
                                        let (block, lane) = match layout {
                                            Storage::Aos => (i as u128, 0),
                                            Storage::Soa => (0, i as u128),
                                            Storage::Aosoa(_) => (i as u128 / width, i as u128 % width),
                                        };
                                        let expected = row * block + offsets[j] + strides[j] * lane;
                                        assert_eq!(plan.offset(i,j).map(u128::from), Some(expected));
                                    }
                                }
                            }
                            assert_eq!(plan.offset(len,0), None);
                            assert_eq!(plan.offset(0,2), None);
                            accepted += 1;
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 3432);
        assert_eq!(cases, accepted + denied);
        assert_eq!((accepted, denied), (1128, 2304));
        println!("MIXED_LAYOUT_WIDTH cases={cases} accepted={accepted} denied={denied}");
    }

    #[test]
    fn protects_column_alignment_even_for_nonmultiple_sizes() {
        let plan = Plan::new(
            Storage::Soa,
            vec![ScalarField { size: 9, align: 8 }, ScalarField { size: 1, align: 1 }],
            3,
        )
        .unwrap();
        assert_eq!(plan.offset(1, 0), Some(16));
        assert_eq!(plan.offset(2, 0), Some(32));
        assert_eq!(plan.offset(0, 1), Some(48));
    }
}
