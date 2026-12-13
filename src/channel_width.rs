//! Numeric Channel payload witness, independent of runtime storage or ABI.
//! This stage recognizes only the five signed source spellings. In particular
//! int and i64 are distinct source contracts, even where both use 64 bits.
//! No handle, allocation, write, ownership transfer, or emission is granted.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadWidth { Int, I8, I16, I32, I64 }

impl PayloadWidth {
    pub fn from_source(name: &str) -> Option<Self> {
        match name {
            "int" => Some(Self::Int), "i8" => Some(Self::I8),
            "i16" => Some(Self::I16), "i32" => Some(Self::I32),
            "i64" => Some(Self::I64), _ => None,
        }
    }
    pub fn accepts_literal(self, value: i64) -> bool {
        match self {
            Self::I8 => i8::try_from(value).is_ok(),
            Self::I16 => i16::try_from(value).is_ok(),
            Self::I32 => i32::try_from(value).is_ok(),
            Self::Int | Self::I64 => true,
        }
    }
}

/// Parse a concrete numeric Channel type at a known type position.
/// Return the source witness, never a runtime capability.
pub fn parse(tokens: &[Token], at: usize) -> Result<(PayloadWidth, usize), Diagnostic> {
    let fail = |i: usize, code, msg| Diagnostic::new(tokens.get(i).map_or(Pos::default(), |t| t.pos), code, msg);
    if !matches!(tokens.get(at).map(|t| &t.tok), Some(Tok::Ident(n)) if n == "Channel")
        || tokens.get(at + 1).map(|t| &t.tok) != Some(&Tok::Lt) {
        return Err(fail(at, "E_CHANNEL_TYPE", "expected Channel<signed numeric type>"));
    }
    let width = match tokens.get(at + 2).map(|t| &t.tok) {
        Some(Tok::Ident(n)) => PayloadWidth::from_source(n),
        _ => None,
    }.ok_or_else(|| fail(at + 2, "E_UNSUPPORTED_TYPE", "Channel payload needs a supported concrete signed numeric source width"))?;
    if tokens.get(at + 3).map(|t| &t.tok) != Some(&Tok::Gt) {
        return Err(fail(at + 3, "E_CHANNEL_TYPE", "expected closing Channel type argument"));
    }
    Ok((width, at + 4))
}

/// Fixed-width constraint ledger for a later typed generic binder.
/// Unknown evidence is never a width; a failed observation is atomic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WidthSlots([Option<PayloadWidth>; 4]);
impl WidthSlots {
    pub fn observe(&mut self, slot: usize, width: PayloadWidth, pos: Pos) -> Result<(), Diagnostic> {
        let entry = self.0.get_mut(slot).ok_or_else(|| Diagnostic::new(pos, "E_SOURCE_LIMIT", "Channel generic slot out of range"))?;
        if entry.is_some_and(|old| old != width) {
            return Err(Diagnostic::new(pos, "E_CHANNEL_WIDTH", "incompatible numeric Channel payload width in one generic slot"));
        }
        *entry = Some(width);
        Ok(())
    }
    pub fn get(&self, slot: usize) -> Option<PayloadWidth> {
        self.0.get(slot).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIDTHS: [PayloadWidth; 5] = [PayloadWidth::Int, PayloadWidth::I8, PayloadWidth::I16, PayloadWidth::I32, PayloadWidth::I64];
    #[test]
    fn concrete_source_types_preserve_identity() {
        for (name, width) in ["int","i8","i16","i32","i64"].into_iter().zip(WIDTHS) {
            let t = crate::lexer::lex(&format!("Channel<{name}>")).unwrap();
            assert_eq!(parse(&t,0).unwrap(),(width,4));
            assert_eq!(t[4].tok,Tok::Eof);
        }
        for source in ["Channel<>","Channel<T>","Channel<bool>","Channel<i8,int>","Channel<Channel<i8>>","Channel<i8"] {
            let t = crate::lexer::lex(source).unwrap();
            assert!(parse(&t,0).is_err(),"{source}");
        }
    }
    #[test]
    fn repeated_slot_agreement_is_atomic_and_independent() {
        for a in WIDTHS { for b in WIDTHS { for c in WIDTHS {
            let mut slots=WidthSlots::default();
            slots.observe(0,a,Pos::default()).unwrap();
            slots.observe(1,b,Pos::default()).unwrap();
            let before=slots;
            assert_eq!(slots.observe(0,c,Pos::default()).is_ok(),a==c);
            assert_eq!(slots,before);
            assert_eq!(slots.get(1),Some(b));
            assert_eq!(slots.get(2),None);
            assert!(slots.observe(4,c,Pos::default()).is_err());
            assert_eq!(slots,before);
        }}}
    }
    #[test]
    fn signed_literal_bounds_do_not_widen_typed_witnesses() {
        for n in -32769i64..=32768 {
            assert_eq!(PayloadWidth::I8.accepts_literal(n),(-128..=127).contains(&n));
            assert_eq!(PayloadWidth::I16.accepts_literal(n),(-32768..=32767).contains(&n));
        }
        for n in [i32::MIN as i64-1,i32::MIN as i64,i32::MAX as i64,i32::MAX as i64+1,i64::MIN,i64::MAX] {
            assert_eq!(PayloadWidth::I32.accepts_literal(n),(i32::MIN as i64..=i32::MAX as i64).contains(&n));
            assert!(PayloadWidth::Int.accepts_literal(n));
            assert!(PayloadWidth::I64.accepts_literal(n));
        }
    }
    #[test]
    fn actual_compiler_never_emits_unlowered_channel_signature() {
        for ty in ["int","i8","i16","i32","i64"] {
            let source=format!("fnc pass(Channel<{ty}> x): Channel<{ty}> {{ return x; }} pub fnc main(): int {{ return 42; }}");
            let error=crate::compile(&source).expect_err(&source);
            assert_eq!(error.code,"E_CHANNEL_GUEST_UNSUPPORTED","{error}");
        }
    }
}
