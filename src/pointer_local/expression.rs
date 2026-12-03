//! Independent bounded postfix receipt for the admitted arithmetic grammar.
//! Source tokens are retained for the production parser. The receipt preserves
//! operator, operand order, literal value and repeated use. Only the checker's
//! documented representable literal unary-negation fold is normalized.
use crate::ast::BinOp;
use crate::lexer::{Tok,Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Atom { Literal(i64), Copy(u8), Neg, Binary(BinOp) }

#[derive(Clone, Copy)]
enum Op { Open, Neg, Binary(BinOp) }
impl Op {
    fn precedence(self)->u8 {
        match self {
            Self::Open => 0, Self::Neg => 3,
            Self::Binary(BinOp::Mul|BinOp::Div) => 2,
            Self::Binary(_) => 1,
        }
    }
    fn emit(self, out:&mut Vec<Atom>)->Option<()> {
        match self {
            Self::Open => return None,
            Self::Neg => {
                if let Some(Atom::Literal(n))=out.last_mut() {
                    if let Some(v)=n.checked_neg(){*n=v;return Some(());}
                }
                out.push(Atom::Neg);
            }
            Self::Binary(op)=>out.push(Atom::Binary(op)),
        }
        Some(())
    }
}

/// Iterative shunting yard, independent of production expression parsing.
/// Called only after bounded lexical admission; also validates its own shape.
pub(super) fn source(tokens:&[Token], copies:&[&str])->Option<Vec<Atom>> {
    if tokens.is_empty()||tokens.len()>128||copies.is_empty()||copies.len()>8{return None;}
    let mut out=Vec::new();
    let mut ops:Vec<Op>=Vec::new();
    let mut operand=true;
    let mut depth=0usize;
    for t in tokens {
        match &t.tok {
            Tok::Int(Some(n)) if operand => {out.push(Atom::Literal(i64::try_from(*n).ok()?));operand=false;}
            Tok::Ident(name) if operand => {
                let slot=copies.iter().position(|n|*n==name.as_str())?;
                out.push(Atom::Copy(slot as u8));operand=false;
            }
            Tok::Minus if operand => ops.push(Op::Neg),
            Tok::LParen if operand && depth<16 => {ops.push(Op::Open);depth+=1;}
            Tok::RParen if !operand && depth>0 => {
                loop {let op=ops.pop()?;if matches!(op,Op::Open){break;}op.emit(&mut out)?;}
                depth-=1;
            }
            Tok::Plus|Tok::Minus|Tok::Star|Tok::Slash if !operand => {
                let op=Op::Binary(match t.tok {Tok::Plus=>BinOp::Add,Tok::Minus=>BinOp::Sub,Tok::Star=>BinOp::Mul,Tok::Slash=>BinOp::Div,_=>return None});
                while ops.last().is_some_and(|p|p.precedence()>=op.precedence()){
                    ops.pop()?.emit(&mut out)?;
                }
                ops.push(op);operand=true;
            }
            _=>return None,
        }
    }
    if operand||depth!=0{return None;}
    while let Some(op)=ops.pop(){op.emit(&mut out)?;}
    if !out.iter().any(|x|matches!(x,Atom::Copy(_))){return None;}
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proof(s:&str)->Vec<Atom>{
        let t=crate::lexer::lex(s).unwrap();
        source(&t[..t.len()-1],&["a","b"]).unwrap()
    }
    use Atom::*;
    use BinOp::*;
    #[test]
    fn postfix_retains_precedence_association_and_repetition(){
        assert_eq!(proof("a + b * a"),vec![Copy(0),Copy(1),Copy(0),Binary(Mul),Binary(Add)]);
        assert_eq!(proof("(a + b) * a"),vec![Copy(0),Copy(1),Binary(Add),Copy(0),Binary(Mul)]);
        assert_eq!(proof("a - b - a"),vec![Copy(0),Copy(1),Binary(Sub),Copy(0),Binary(Sub)]);
        assert_eq!(proof("a - (b - a)"),vec![Copy(0),Copy(1),Copy(0),Binary(Sub),Binary(Sub)]);
        assert_eq!(proof("- (a + b) + - ( - 2)"),vec![Copy(0),Copy(1),Binary(Add),Neg,Literal(2),Binary(Add)]);
        assert_eq!(proof("a / -2"),vec![Copy(0),Literal(-2),Binary(Div)]);
    }
}
