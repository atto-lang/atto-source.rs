//! Reference interval rules for AttoSpec gradual verification v1.
//! Inputs are abstract facts, NOT authenticated compiler SSA facts.
//! ModelSafe is not authorization to erase a production runtime check.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    lo: i64,
    hi: i64,
}

impl Interval {
    pub fn new(lo: i64, hi: i64) -> Option<Self> {
        (lo <= hi).then_some(Self { lo, hi })
    }
    pub const fn full() -> Self {
        Self { lo: i64::MIN, hi: i64::MAX }
    }
    fn contains(self, x: i64) -> bool {
        self.lo <= x && x <= self.hi
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Obligation {
    Add(Interval, Interval),
    Sub(Interval, Interval),
    Mul(Interval, Interval),
    Neg(Interval),
    Div(Interval, Interval),
    Index { index: Interval, length: Interval },
    Narrow { value: Interval, destination: Interval },
    Slice { start: Interval, stop: Interval, length: Interval },
    Extent { count: Interval, stride: Interval },
    Rem(Interval),
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    ModelSafe,
    Unknown,
    Unsupported,
}

fn in_i64(lo: i128, hi: i128) -> bool {
    lo >= i128::from(i64::MIN) && hi <= i128::from(i64::MAX)
}

pub fn classify(obligation: Obligation) -> Outcome {
    use Obligation::*;
    let safe = match obligation {
        Add(a, b) => in_i64(
            i128::from(a.lo) + i128::from(b.lo),
            i128::from(a.hi) + i128::from(b.hi),
        ),
        Sub(a, b) => in_i64(
            i128::from(a.lo) - i128::from(b.hi),
            i128::from(a.hi) - i128::from(b.lo),
        ),
        Mul(a, b) => {
            let corners = [
                i128::from(a.lo) * i128::from(b.lo),
                i128::from(a.lo) * i128::from(b.hi),
                i128::from(a.hi) * i128::from(b.lo),
                i128::from(a.hi) * i128::from(b.hi),
            ];
            in_i64(*corners.iter().min().unwrap(), *corners.iter().max().unwrap())
        }
        Neg(a) => !a.contains(i64::MIN),
        Div(a, b) => !(b.contains(0) || (a.contains(i64::MIN) && b.contains(-1))),
        Index { index, length } => length.lo >= 0 && index.lo >= 0 && index.hi < length.lo,
        Narrow { value, destination } => destination.lo <= value.lo && value.hi <= destination.hi,
        Slice { start, stop, length } => start.lo >= 0 && start.hi <= stop.lo && stop.hi <= length.lo,
        Extent { count, stride } => count.lo >= 0 && stride.lo >= 0 &&
            i128::from(count.hi) * i128::from(stride.hi) <= i128::from(i64::MAX),
        // Atto signed remainder has no MIN / -1 overflow; divisor zero is the only arithmetic hazard.
        Rem(divisor) => !divisor.contains(0),
        Unsupported => return Outcome::Unsupported,
    };
    if safe { Outcome::ModelSafe } else { Outcome::Unknown }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Checked,
    Report,
    Require,
    Certify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    KeepRuntimeCheck,
    CandidateForSourceValidation,
    RequiredProofMissing,
    CertificationMissing,
}

// The reference decision never authorizes code generation or check elision.
// Source validation and certificate authentication are deliberately not modeled.
pub fn disposition(policy: Policy, result: Outcome) -> Disposition {
    use Disposition::*;
    match (policy, result) {
        (Policy::Certify, _) => CertificationMissing,
        (_, Outcome::ModelSafe) => CandidateForSourceValidation,
        (Policy::Require, _) => RequiredProofMissing,
        (Policy::Checked | Policy::Report, _) => KeepRuntimeCheck,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iv(lo: i64, hi: i64) -> Interval {
        Interval::new(lo, hi).unwrap()
    }

    #[test]
    fn malformed_interval_is_not_vacuously_safe() {
        assert_eq!(Interval::new(2, 1), None);
        assert_eq!(Interval::new(i64::MAX, i64::MIN), None);
    }

    #[test]
    fn add_and_sub_extrema_and_order() {
        assert_eq!(classify(Obligation::Add(iv(1, 5), iv(2, 9))), Outcome::ModelSafe);
        assert_eq!(classify(Obligation::Add(iv(i64::MAX, i64::MAX), iv(0, 1))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Sub(iv(i64::MIN, i64::MIN), iv(0, 1))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Sub(iv(0, 0), iv(i64::MIN, i64::MIN))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Sub(iv(i64::MIN, i64::MIN), iv(0, 0))), Outcome::ModelSafe);
    }

    #[test]
    fn multiplication_all_corners() {
        assert_eq!(classify(Obligation::Mul(iv(-5, 2), iv(-3, 7))), Outcome::ModelSafe);
        assert_eq!(classify(Obligation::Mul(Interval::full(), iv(0, 0))), Outcome::ModelSafe);
        assert_eq!(classify(Obligation::Mul(iv(i64::MIN, -1), iv(-1, 0))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Mul(iv(i64::MIN, i64::MAX), iv(2, 2))), Outcome::Unknown);
    }

    #[test]
    fn division_and_negation_distinguish_hazards() {
        assert_eq!(classify(Obligation::Div(Interval::full(), iv(1, 9))), Outcome::ModelSafe);
        assert_eq!(classify(Obligation::Div(Interval::full(), iv(-1, -1))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Div(iv(i64::MIN + 1, 0), iv(-1, -1))), Outcome::ModelSafe);
        assert_eq!(classify(Obligation::Div(iv(1, 2), iv(-1, 1))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Neg(iv(i64::MIN, 0))), Outcome::Unknown);
        assert_eq!(classify(Obligation::Neg(iv(i64::MIN + 1, i64::MAX))), Outcome::ModelSafe);
    }

    #[test]
    fn index_uses_smallest_length_and_strict_upper_bound() {
        let check = |i, l| classify(Obligation::Index { index: i, length: l });
        assert_eq!(check(iv(0, 4), iv(5, 10)), Outcome::ModelSafe);
        assert_eq!(check(iv(0, 5), iv(5, 10)), Outcome::Unknown);
        assert_eq!(check(iv(-1, 0), iv(5, 10)), Outcome::Unknown);
        assert_eq!(check(iv(0, 0), iv(0, 10)), Outcome::Unknown);
        assert_eq!(check(iv(0, 0), iv(-1, 10)), Outcome::Unknown);
    }

    #[test]
    fn narrowing_slice_extent_and_remainder() {
        use Obligation::*;
        use Outcome::*;
        assert_eq!(classify(Narrow { value: iv(0, 255), destination: iv(0, 255) }), ModelSafe);
        assert_eq!(classify(Narrow { value: iv(0, 256), destination: iv(0, 255) }), Unknown);
        assert_eq!(classify(Narrow { value: iv(-1, 255), destination: iv(0, 255) }), Unknown);
        assert_eq!(classify(Slice { start: iv(0, 2), stop: iv(2, 4), length: iv(4, 8) }), ModelSafe);
        assert_eq!(classify(Slice { start: iv(0, 3), stop: iv(2, 4), length: iv(4, 8) }), Unknown);
        assert_eq!(classify(Slice { start: iv(0, 0), stop: iv(0, 0), length: iv(0, 0) }), ModelSafe);
        assert_eq!(classify(Slice { start: iv(-1, 0), stop: iv(0, 0), length: iv(0, 0) }), Unknown);
        assert_eq!(classify(Slice { start: iv(0, 0), stop: iv(1, 1), length: iv(0, 5) }), Unknown);
        assert_eq!(classify(Extent { count: iv(0, i64::MAX), stride: iv(0, 1) }), ModelSafe);
        assert_eq!(classify(Extent { count: iv(0, i64::MAX), stride: iv(0, 2) }), Unknown);
        assert_eq!(classify(Extent { count: iv(-1, 0), stride: iv(0, 0) }), Unknown);
        assert_eq!(classify(Rem(iv(-1, -1))), ModelSafe);
        assert_eq!(classify(Rem(iv(-1, 1))), Unknown);
    }

    #[test]
    fn policies_cannot_promote_missing_or_model_only_evidence() {
        use Disposition::*;
        for missing in [Outcome::Unknown, Outcome::Unsupported] {
            assert_eq!(disposition(Policy::Checked, missing), KeepRuntimeCheck);
            assert_eq!(disposition(Policy::Report, missing), KeepRuntimeCheck);
            assert_eq!(disposition(Policy::Require, missing), RequiredProofMissing);
        }
        for outcome in [Outcome::ModelSafe, Outcome::Unknown, Outcome::Unsupported] {
            assert_eq!(disposition(Policy::Certify, outcome), CertificationMissing);
        }
        assert_eq!(disposition(Policy::Require, Outcome::ModelSafe), CandidateForSourceValidation);
        assert_eq!(classify(Obligation::Unsupported), Outcome::Unsupported);
    }

    #[test]
    fn interval_oracle_checks_every_pair_of_boundary_intervals() {
        let points = [i64::MIN, i64::MIN + 1, -2, -1, 0, 1, 2, i64::MAX - 1, i64::MAX];
        let ranges: Vec<_> = points.iter().flat_map(|&lo| {
            points.iter().copied().filter(move |&hi| lo <= hi).map(move |hi| iv(lo, hi))
        }).collect();
        for &a in &ranges {
            for &b in &ranges {
                for x in points.into_iter().filter(|&x| a.contains(x)) {
                    for y in points.into_iter().filter(|&y| b.contains(y)) {
                        for (obligation, valid) in [
                            (Obligation::Add(a, b), x.checked_add(y).is_some()),
                            (Obligation::Sub(a, b), x.checked_sub(y).is_some()),
                            (Obligation::Mul(a, b), x.checked_mul(y).is_some()),
                            (Obligation::Div(a, b), x.checked_div(y).is_some()),
                            (Obligation::Index { index: a, length: b }, x >= 0 && x < y),
                            (Obligation::Narrow { value: a, destination: b }, b.contains(x)),
                            (Obligation::Extent { count: a, stride: b }, x >= 0 && y >= 0 && x.checked_mul(y).is_some()),
                            (Obligation::Rem(b), y != 0),
                        ] {
                            assert!(classify(obligation) != Outcome::ModelSafe || valid,
                                "{obligation:?} falsely admitted {x}, {y}");
                        }
                    }
                }
            }
        }
    }
}


/// Reference path-local facts for immutable scalar SSA values. A real producer
/// must independently establish function identity, SSA validity, dominance,
/// branch polarity and reachability. No memory, calls or loops are modeled.
pub mod scalar_path {
    use super::{classify, Interval, Obligation, Outcome};
    use std::collections::BTreeMap;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct ValueId(pub u32);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Compare { Lt, Le, Gt, Ge, Eq, Ne }

    impl Compare {
        fn negate(self) -> Self {
            match self {
                Self::Lt => Self::Ge, Self::Le => Self::Gt,
                Self::Gt => Self::Le, Self::Ge => Self::Lt,
                Self::Eq => Self::Ne, Self::Ne => Self::Eq,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FactError { DuplicateValue, MissingValue, Contradiction, Budget }

    #[derive(Clone, Debug, Default)]
    pub struct PathFacts {
        values: BTreeMap<ValueId, Interval>,
    }

    impl PathFacts {
        // Inputs are full-width parameters or literal definitions only.
        // No external range assertion API.
        pub fn parameter(&mut self, id: ValueId) -> Result<(), FactError> {
            self.define(id, Interval::full())
        }
        pub fn constant(&mut self, id: ValueId, n: i64) -> Result<(), FactError> {
            self.define(id, Interval { lo: n, hi: n })
        }
        fn define(&mut self, id: ValueId, range: Interval) -> Result<(), FactError> {
            if self.values.contains_key(&id) { return Err(FactError::DuplicateValue); }
            if self.values.len() >= 4096 { return Err(FactError::Budget); }
            self.values.insert(id, range);
            Ok(())
        }
        pub fn interval(&self, id: ValueId) -> Result<Interval, FactError> {
            self.values.get(&id).copied().ok_or(FactError::MissingValue)
        }
        // Refine a cloned path on a comparison with an actual constant SSA
        // operand. False edges use the exact logical complement. Interior
        // holes from != are conservatively kept; contradictory paths return
        // an error, never a proof or an empty interval.
        pub fn branch(&self, id: ValueId, cmp: Compare, literal: ValueId, taken: bool)
            -> Result<Self, FactError>
        {
            let r = self.interval(id)?;
            let c = self.interval(literal)?;
            if c.lo != c.hi { return Ok(self.clone()); }
            let k = c.lo;
            let cmp = if taken { cmp } else { cmp.negate() };
            let (lo, hi) = match cmp {
                Compare::Lt => (r.lo, r.hi.min(k.checked_sub(1).ok_or(FactError::Contradiction)?)),
                Compare::Le => (r.lo, r.hi.min(k)),
                Compare::Gt => (r.lo.max(k.checked_add(1).ok_or(FactError::Contradiction)?), r.hi),
                Compare::Ge => (r.lo.max(k), r.hi),
                Compare::Eq => (r.lo.max(k), r.hi.min(k)),
                Compare::Ne if r.lo == k => (r.lo.checked_add(1).ok_or(FactError::Contradiction)?, r.hi),
                Compare::Ne if r.hi == k => (r.lo, r.hi.checked_sub(1).ok_or(FactError::Contradiction)?),
                Compare::Ne => (r.lo, r.hi),
            };
            let refined = Interval::new(lo, hi).ok_or(FactError::Contradiction)?;
            let mut next = self.clone();
            next.values.insert(id, refined);
            Ok(next)
        }

        /// Join two independently validated incoming edges. Keep only values
        /// inherited from the common predecessor; branch-local definitions
        /// require real SSA phi validation, which this model does not supply.
        /// Caller must establish edge completeness and matching SSA provenance.
        pub fn merge_inherited(&self, left: &Self, right: &Self)
            -> Result<Self, FactError>
        {
            let mut joined = Self::default();
            for (&id, &base) in &self.values {
                let a = left.interval(id)?;
                let b = right.interval(id)?;
                // Incoming facts must refine, never widen, inherited facts.
                if a.lo < base.lo || a.hi > base.hi || b.lo < base.lo || b.hi > base.hi {
                    return Err(FactError::Contradiction);
                }
                joined.define(id, Interval { lo: a.lo.min(b.lo), hi: a.hi.max(b.hi) })?;
            }
            Ok(joined)
        }

        /// Transfer a checked operation to its normal continuation, using
        /// a fresh result SSA ID. Unknown inputs never become proof evidence;
        /// retain the original check and use a full-width result on success.
        /// No result fact is available on the exceptional edge.
        pub fn checked_result(&mut self, result: ValueId, op: Arithmetic,
            lhs: ValueId, rhs: ValueId) -> Result<Outcome, FactError>
        {
            let a = self.interval(lhs)?;
            let b = self.interval(rhs)?;
            let outcome = self.arithmetic(op, lhs, rhs)?;
            let range = if outcome == Outcome::ModelSafe {
                let (lo, hi) = match op {
                    Arithmetic::Add => (i128::from(a.lo)+i128::from(b.lo), i128::from(a.hi)+i128::from(b.hi)),
                    Arithmetic::Subtract => (i128::from(a.lo)-i128::from(b.hi), i128::from(a.hi)-i128::from(b.lo)),
                    Arithmetic::Multiply => {
                        let c = [i128::from(a.lo)*i128::from(b.lo), i128::from(a.lo)*i128::from(b.hi),
                            i128::from(a.hi)*i128::from(b.lo), i128::from(a.hi)*i128::from(b.hi)];
                        (*c.iter().min().unwrap(), *c.iter().max().unwrap())
                    }
                    // Quotient range is conservatively full-width in v1.
                    Arithmetic::Divide => (i128::from(i64::MIN), i128::from(i64::MAX)),
                };
                Interval::new(i64::try_from(lo).map_err(|_| FactError::Contradiction)?,
                    i64::try_from(hi).map_err(|_| FactError::Contradiction)?).ok_or(FactError::Contradiction)?
            } else { Interval::full() };
            self.define(result, range)?;
            Ok(outcome)
        }

        pub fn arithmetic(&self, op: Arithmetic, lhs: ValueId, rhs: ValueId)
            -> Result<Outcome, FactError>
        {
            let a = self.interval(lhs)?;
            let b = self.interval(rhs)?;
            Ok(classify(match op {
                Arithmetic::Add => Obligation::Add(a, b),
                Arithmetic::Subtract => Obligation::Sub(a, b),
                Arithmetic::Multiply => Obligation::Mul(a, b),
                Arithmetic::Divide => Obligation::Div(a, b),
            }))
        }
    }

    #[derive(Clone, Copy, Debug)]
    pub enum Arithmetic { Add, Subtract, Multiply, Divide }
}

#[cfg(test)]
mod path_tests {
    use super::{scalar_path::*, *};

    #[test]
    fn true_false_edges_are_separate_and_guarded_division_is_safe() {
        let mut facts = PathFacts::default();
        let (a,b,z) = (ValueId(0),ValueId(1),ValueId(2));
        facts.parameter(a).unwrap(); facts.parameter(b).unwrap(); facts.constant(z,0).unwrap();
        let positive = facts.branch(b,Compare::Gt,z,true).unwrap();
        let nonpositive = facts.branch(b,Compare::Gt,z,false).unwrap();
        assert_eq!(positive.arithmetic(Arithmetic::Divide,a,b), Ok(Outcome::ModelSafe));
        assert_eq!(nonpositive.arithmetic(Arithmetic::Divide,a,b), Ok(Outcome::Unknown));
        assert_eq!(facts.arithmetic(Arithmetic::Divide,a,b), Ok(Outcome::Unknown));
    }

    #[test]
    fn reassignment_requires_new_identity_and_missing_values_fail_closed() {
        let mut facts = PathFacts::default();
        let (a,b,z,new_b) = (ValueId(0),ValueId(1),ValueId(2),ValueId(3));
        facts.parameter(a).unwrap(); facts.parameter(b).unwrap(); facts.constant(z,0).unwrap();
        let mut path = facts.branch(b,Compare::Gt,z,true).unwrap();
        assert_eq!(path.constant(b,0), Err(FactError::DuplicateValue));
        path.constant(new_b,0).unwrap();
        assert_eq!(path.arithmetic(Arithmetic::Divide,a,new_b), Ok(Outcome::Unknown));
        assert_eq!(path.arithmetic(Arithmetic::Divide,a,ValueId(99)), Err(FactError::MissingValue));
    }

    #[test]
    fn strict_boundaries_and_contradictions_never_wrap() {
        let mut f = PathFacts::default();
        let (a,min,max) = (ValueId(0),ValueId(1),ValueId(2));
        f.parameter(a).unwrap(); f.constant(min,i64::MIN).unwrap(); f.constant(max,i64::MAX).unwrap();
        assert!(matches!(f.branch(a,Compare::Lt,min,true), Err(FactError::Contradiction)));
        assert!(matches!(f.branch(a,Compare::Gt,max,true), Err(FactError::Contradiction)));
        let p=f.branch(a,Compare::Eq,min,true).unwrap();
        assert!(matches!(p.branch(a,Compare::Ne,min,true), Err(FactError::Contradiction)));
    }

    #[test]
    fn interior_not_equal_does_not_create_unsound_interval() {
        let mut f=PathFacts::default();
        let (a,b,z)=(ValueId(0),ValueId(1),ValueId(2));
        f.parameter(a).unwrap(); f.parameter(b).unwrap(); f.constant(z,0).unwrap();
        let p=f.branch(b,Compare::Ne,z,true).unwrap();
        assert_eq!(p.arithmetic(Arithmetic::Divide,a,b),Ok(Outcome::Unknown));
    }

    #[test]
    fn refinement_contains_every_concrete_value_satisfying_edge() {
        let points=[i64::MIN,i64::MIN+1,-2,-1,0,1,2,i64::MAX-1,i64::MAX];
        for k in points {
            for cmp in [Compare::Lt,Compare::Le,Compare::Gt,Compare::Ge,Compare::Eq,Compare::Ne] {
                for taken in [false,true] {
                    let mut f=PathFacts::default();
                    f.parameter(ValueId(0)).unwrap(); f.constant(ValueId(1),k).unwrap();
                    let result=f.branch(ValueId(0),cmp,ValueId(1),taken);
                    for x in points {
                        let predicate=match cmp {
                            Compare::Lt=>x<k,Compare::Le=>x<=k,Compare::Gt=>x>k,
                            Compare::Ge=>x>=k,Compare::Eq=>x==k,Compare::Ne=>x!=k,
                        };
                        if predicate==taken {
                            assert!(result.as_ref().unwrap().interval(ValueId(0)).unwrap().contains(x));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::{scalar_path::*, *};

    #[test]
    fn branch_join_forgets_one_sided_safety() {
        let mut root = PathFacts::default();
        let (a,b,z,local)=(ValueId(0),ValueId(1),ValueId(2),ValueId(3));
        root.parameter(a).unwrap(); root.parameter(b).unwrap(); root.constant(z,0).unwrap();
        let mut yes=root.branch(b,Compare::Gt,z,true).unwrap();
        let no=root.branch(b,Compare::Gt,z,false).unwrap();
        yes.constant(local,7).unwrap();
        assert_eq!(yes.arithmetic(Arithmetic::Divide,a,b),Ok(Outcome::ModelSafe));
        let merged=root.merge_inherited(&yes,&no).unwrap();
        assert_eq!(merged.arithmetic(Arithmetic::Divide,a,b),Ok(Outcome::Unknown));
        assert_eq!(merged.interval(local),Err(FactError::MissingValue));
        assert_eq!(merged.interval(b),Ok(Interval::full()));
    }

    #[test]
    fn join_requires_both_incoming_definitions_and_refinement() {
        let mut root=PathFacts::default(); root.constant(ValueId(0),1).unwrap();
        let missing=PathFacts::default();
        assert!(matches!(root.merge_inherited(&root,&missing),Err(FactError::MissingValue)));
        let mut unrelated=PathFacts::default(); unrelated.parameter(ValueId(0)).unwrap();
        assert!(matches!(root.merge_inherited(&root,&unrelated),Err(FactError::Contradiction)));
    }

    #[test]
    fn normal_continuation_propagates_safe_arithmetic_only() {
        let mut f=PathFacts::default();
        let (a,b,c,d,e)=(ValueId(0),ValueId(1),ValueId(2),ValueId(3),ValueId(4));
        f.constant(a,6).unwrap(); f.constant(b,7).unwrap();
        let exceptional=f.clone();
        assert_eq!(f.checked_result(c,Arithmetic::Multiply,a,b),Ok(Outcome::ModelSafe));
        assert_eq!(f.interval(c),Interval::new(42,42).ok_or(FactError::Contradiction));
        assert_eq!(exceptional.interval(c),Err(FactError::MissingValue));
        f.parameter(d).unwrap();
        assert_eq!(f.checked_result(e,Arithmetic::Add,d,b),Ok(Outcome::Unknown));
        assert_eq!(f.interval(e),Ok(Interval::full()));
        assert_eq!(f.checked_result(c,Arithmetic::Add,a,b),Err(FactError::DuplicateValue));
        assert_eq!(f.interval(c),Interval::new(42,42).ok_or(FactError::Contradiction));
    }

    #[test]
    fn safe_result_interval_contains_sampled_concrete_results() {
        for a in -8i64..=8 {
            for b in -8i64..=8 {
                for op in [Arithmetic::Add,Arithmetic::Subtract,Arithmetic::Multiply,Arithmetic::Divide] {
                    let mut f=PathFacts::default();
                    f.constant(ValueId(0),a).unwrap(); f.constant(ValueId(1),b).unwrap();
                    let verdict=f.checked_result(ValueId(2),op,ValueId(0),ValueId(1)).unwrap();
                    let expected=match op {
                        Arithmetic::Add=>a.checked_add(b),Arithmetic::Subtract=>a.checked_sub(b),
                        Arithmetic::Multiply=>a.checked_mul(b),Arithmetic::Divide=>a.checked_div(b),
                    };
                    if let Some(v)=expected { assert!(f.interval(ValueId(2)).unwrap().contains(v)); }
                    else { assert_ne!(verdict,Outcome::ModelSafe); }
                }
            }
        }
    }
}

 
/// Reference selection model, not a manifest parser or compiler authorization.
/// Scope identities must originate in the independently resolved compiler tree.
pub mod scoped_policy {
    use std::collections::BTreeSet;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct ScopeId(pub u32);

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Property { Arithmetic, Bounds, Conversion }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Enforcement { #[default] Checked, Require, Certify }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Selection {
        pub enforcement: Enforcement,
        pub report: bool,
        pub search: bool,
    }

    impl Selection {
        // A child or reporting rule cannot silently weaken inherited admission.
        pub fn combine(self, other: Self) -> Self {
            let enforcement = self.enforcement.max(other.enforcement);
            Self {
                enforcement,
                report: self.report || other.report,
                search: self.search || other.search || enforcement != Enforcement::Checked,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Rule {
        pub scope: ScopeId,
        pub property: Property,
        pub selection: Selection,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SelectionError { EmptyChain, DuplicateScope, DuplicateRule, Budget }

    /// The chain contains exact resolved IDs from root to selected obligation.
    /// This model cannot authenticate that the caller supplied the real chain.
    /// Rules outside that chain or for another property have no effect.
    pub fn select(chain: &[ScopeId], property: Property, rules: &[Rule], minimum: Selection)
        -> Result<Selection, SelectionError>
    {
        if chain.is_empty() { return Err(SelectionError::EmptyChain); }
        if chain.len() > 256 || rules.len() > 4096 { return Err(SelectionError::Budget); }
        let mut scopes = BTreeSet::new();
        for id in chain {
            if !scopes.insert(*id) { return Err(SelectionError::DuplicateScope); }
        }
        let mut unique = BTreeSet::new();
        let mut result = Selection::default().combine(minimum);
        for rule in rules {
            if !unique.insert((rule.scope,rule.property)) { return Err(SelectionError::DuplicateRule); }
            if rule.property == property && scopes.contains(&rule.scope) {
                result = result.combine(rule.selection);
            }
        }
        Ok(result)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn rule(scope: u32, property: Property, enforcement: Enforcement, report: bool) -> Rule {
            Rule { scope: ScopeId(scope), property, selection: Selection { enforcement, report, search: false } }
        }

        #[test]
        fn selected_callable_only_and_unannotated_default() {
            let rules=[rule(2,Property::Arithmetic,Enforcement::Require,false)];
            let root=[ScopeId(0),ScopeId(1)];
            assert_eq!(select(&root,Property::Arithmetic,&rules,Selection::default()),Ok(Selection::default()));
            let chain=[ScopeId(0),ScopeId(1),ScopeId(2)];
            let required=select(&chain,Property::Arithmetic,&rules,Selection::default()).unwrap();
            assert_eq!(required.enforcement,Enforcement::Require);
            assert!(required.search);
            assert_eq!(select(&chain,Property::Bounds,&rules,Selection::default()),Ok(Selection::default()));
        }

        #[test]
        fn report_cannot_downgrade_parent_or_release_minimum() {
            let rules=[rule(0,Property::Bounds,Enforcement::Require,false),rule(2,Property::Bounds,Enforcement::Checked,true)];
            let chain=[ScopeId(0),ScopeId(2)];
            let actual=select(&chain,Property::Bounds,&rules,Selection::default()).unwrap();
            assert_eq!(actual,Selection { enforcement: Enforcement::Require, report:true,search:true });
            let minimum=Selection { enforcement: Enforcement::Certify, report:false,search:false };
            assert_eq!(select(&chain,Property::Bounds,&rules,minimum).unwrap().enforcement,Enforcement::Certify);
        }

        #[test]
        fn malformed_scope_and_duplicate_rules_reject() {
            let r=rule(0,Property::Arithmetic,Enforcement::Require,false);
            assert_eq!(select(&[],Property::Arithmetic,&[],Selection::default()),Err(SelectionError::EmptyChain));
            assert_eq!(select(&[ScopeId(0),ScopeId(0)],Property::Arithmetic,&[],Selection::default()),Err(SelectionError::DuplicateScope));
            assert_eq!(select(&[ScopeId(0)],Property::Arithmetic,&[r,r],Selection::default()),Err(SelectionError::DuplicateRule));
            assert_eq!(select(&[ScopeId(0);257],Property::Arithmetic,&[],Selection::default()),Err(SelectionError::Budget));
        }

        #[test]
        fn combination_is_monotonic_commutative_and_idempotent_after_normalization() {
            let mut options=Vec::new();
            for enforcement in [Enforcement::Checked,Enforcement::Require,Enforcement::Certify] {
                for report in [false,true] {
                    for search in [false,true] {
                        options.push(Selection::default().combine(Selection{enforcement,report,search}));
                    }
                }
            }
            for &a in &options {
                assert_eq!(a.combine(a),a);
                for &b in &options {
                    let c=a.combine(b);
                    assert_eq!(c,b.combine(a));
                    assert!(c.enforcement>=a.enforcement && c.enforcement>=b.enforcement);
                    for &d in &options {
                        assert_eq!(a.combine(b).combine(d),a.combine(b.combine(d)));
                    }
                }
            }
        }
    }
}
