//! Bounded, nonescaping scalar sequence guest profile.
//! Complete closed-source admission; no host interpretation, aggregate
//! escape, alias, dynamic length, or general collection ABI. Cells are
//! scalarized into independent Wasm locals. Index operands remain signed
//! i64 and are checked at runtime before dispatch.
use crate::ast::{BinOp, Type};
use crate::check::{Import, TE, TExpr, TFunc, TProgram, TStmt};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::sequence_index_plan::checked_slot;

type R<T> = Result<T, Diagnostic>;
const MAX_CELLS: usize = 16;
const MAX_OPS: usize = 32;
// Profile-local code. Cross-backend canonical IndexError identity is pending.
pub const INDEX_PANIC: i32 = 10;

fn denial(pos: Pos) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", "bounded scalar sequence guest: unsupported source shape")
}
struct Cursor<'a> { tokens: &'a [Token], at: usize }
impl Cursor<'_> {
    fn pos(&self) -> Pos { self.tokens.get(self.at).map_or(Pos::default(), |t| t.pos) }
    fn peek(&self) -> &Tok { &self.tokens[self.at.min(self.tokens.len()-1)].tok }
    fn eat(&mut self, tok: Tok) -> bool {
        if *self.peek() != tok { return false; }
        if tok != Tok::Eof { self.at += 1; }
        true
    }
    fn expect(&mut self, tok: Tok) -> R<()> {
        if self.eat(tok) { Ok(()) } else { Err(denial(self.pos())) }
    }
    fn word(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(s) if s == word) {
            self.at += 1; true
        } else { false }
    }
    fn need(&mut self, word: &str) -> R<()> {
        if self.word(word) { Ok(()) } else { Err(denial(self.pos())) }
    }
    fn name(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(name) if !crate::parser::is_reserved(&name)
                && !matches!(name.as_str(), "main"|"int"|"Array"|"Tuple"|"tuple"|"stdio"|"_")
                && !name.starts_with("__") => {
                self.at += 1; Ok(name)
            }
            _ => Err(denial(self.pos()))
        }
    }
    fn integer(&mut self) -> R<i64> {
        let pos = self.pos();
        let neg = self.eat(Tok::Minus);
        match self.peek().clone() {
            Tok::Int(Some(v)) if v <= i64::MAX as u64 => {
                self.at += 1;
                Ok(if neg { -(v as i64) } else { v as i64 })
            }
            Tok::Int(None) if neg => { self.at += 1; Ok(i64::MIN) }
            _ => Err(Diagnostic::new(pos, "E_INTEGER_RANGE", "expected signed i64 literal")),
        }
    }
    fn cell(&mut self, boolean_cells: bool) -> R<i64> {
        if !boolean_cells { return self.integer(); }
        if self.word("false") { Ok(0) } else if self.word("true") { Ok(1) } else { Err(denial(self.pos())) }
    }
    fn result(&mut self, ty: &str) -> R<()> {
        if !self.eat(Tok::Colon) { self.expect(Tok::Arrow)?; }
        self.need(ty)
    }
    fn index(&mut self, index_name: &str) -> R<Index> {
        self.expect(Tok::LBracket)?;
        let i = if self.word(index_name) { Index::Local } else { Index::Literal(self.integer()?) };
        self.expect(Tok::RBracket)?;
        Ok(i)
    }
}
#[derive(Clone,Copy)]
enum Index { Local, Literal(i64) }
enum Op { Read(Index), Write(Index,i64), Sort { descending: bool } }
struct Closed {
    selector: String, selected: i64, cells: Vec<i64>, ops: Vec<Op>, boolean_cells: bool
}
fn parse(p: &mut Cursor<'_>) -> R<Closed> {
    // An ordinary private zero-argument selector; source main calls it once.
    p.need("fnc")?;
    let selector_pos = p.pos();
    let selector = p.name()?;
    if crate::check::reserved_top_level_function_name(&selector) {
        return Err(Diagnostic::new(selector_pos, "E_DUPLICATE",
            format!("'{selector}' is a builtin and cannot be redefined")));
    }
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("int")?;
    p.expect(Tok::LBrace)?; p.need("return")?;
    let selected = p.integer()?;
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?;
    p.need("pub")?; p.need("fnc")?; p.need("main")?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.result("void")?;
    p.expect(Tok::LBrace)?;
    let mut boolean_cells = false;
    let array = if p.word("val") {
        p.need("Array")?; p.expect(Tok::Lt)?; boolean_cells = p.word("bool");
        if !boolean_cells { p.need("int")?; } p.expect(Tok::Gt)?;
        true
    } else { p.need("const")?; false };
    let root = p.name()?;
    if root == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?;
    let close = if array { p.expect(Tok::LBracket)?; Tok::RBracket }
        else { p.need("tuple")?; p.expect(Tok::LParen)?; Tok::RParen };
    let mut cells = Vec::new();
    loop {
        if cells.len() == MAX_CELLS { return Err(denial(p.pos())); }
        cells.push(p.cell(boolean_cells)?);
        if p.eat(close.clone()) { break; }
        p.expect(Tok::Comma)?;
    }
    p.expect(Tok::Semi)?;
    p.need("val")?; p.need("int")?;
    let index = p.name()?;
    if index == root || index == selector { return Err(denial(p.pos())); }
    p.expect(Tok::Assign)?; p.need(&selector)?;
    p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
    let namespace = if boolean_cells { "Boolean" } else { "Integer" };
    let mut ops = Vec::new();
    while !p.word("return") {
        if ops.len() == MAX_OPS { return Err(denial(p.pos())); }
        if p.word("stdio") {
            p.expect(Tok::Dot)?; p.need("println")?;
            p.expect(Tok::LParen)?; p.need(&root)?;
            let i = p.index(&index)?;
            p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
            ops.push(Op::Read(i));
        } else if array && selector != namespace && root != namespace && index != namespace && p.word(namespace) {
            p.expect(Tok::Dot)?; p.need("sort")?;
            p.expect(Tok::LParen)?; p.need(&root)?;
            p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
            ops.push(Op::Sort { descending: false });
        } else if array && p.word(&root) {
            if p.eat(Tok::Dot) {
                let descending = if p.word("sort") { false }
                    else if p.word("sort_desc") { true }
                    else { return Err(denial(p.pos())); };
                p.expect(Tok::LParen)?; p.expect(Tok::RParen)?; p.expect(Tok::Semi)?;
                ops.push(Op::Sort { descending });
            } else {
                let i = p.index(&index)?;
                p.expect(Tok::Assign)?;
                let v = p.cell(boolean_cells)?;
                p.expect(Tok::Semi)?;
                ops.push(Op::Write(i,v));
            }
        } else { return Err(denial(p.pos())); }
    }
    p.expect(Tok::Semi)?; p.expect(Tok::RBrace)?; p.expect(Tok::Eof)?;
    if ops.is_empty() { return Err(denial(p.pos())); }
    Ok(Closed{selector,selected,cells,ops,boolean_cells})
}
fn num(v:i64)->TE { TE{e:TExpr::I64(v),ty:Type::Int} }
fn local(i:u32)->TE { TE{e:TExpr::Local(i),ty:Type::Int} }
fn eq(a:TE,b:TE)->TE { TE{e:TExpr::Bin(BinOp::Eq,Box::new(a),Box::new(b)),ty:Type::Bool} }
fn checked(index:Index,n:usize,selector_slot:u32)->TE {
    let raw=match index { Index::Local=>local(selector_slot), Index::Literal(v)=>num(v) };
    TE{e:TExpr::RefinementCheck(Box::new(raw),0,n as i64-1,INDEX_PANIC),ty:Type::Int}
}
fn print(value:TE)->TStmt {
    TStmt::Expr(TE{e:TExpr::Print{value:Box::new(value),newline:true},ty:Type::Void})
}
// Profile-local logical scalar-local budget, NOT a native machine-stack bound.
// Includes the selector parameter and checked-index scratch. Closed parser
// excludes escaping aliases, suspension and arbitrary calls; those shapes
// must go through a different compiler profile with its own lifetime proof.
const LOGICAL_FRAME_BYTES: u64 = (MAX_CELLS as u64 + 2) * 8;
fn admit_scalar_frame(n: usize, budget: u64) -> R<usize> {
    use crate::collection_storage_placement::{
        plan_strict, Facts, Lifetime, StrictFacts, StrictKind, StrictPlacement,
    };
    let rejected = || Diagnostic::new(Pos::default(), "E_SEQUENCE_PLACEMENT",
        "bounded scalar sequence exceeds its logical local budget");
    if checked_slot(0,n).is_err() { return Err(denial(Pos::default())); }
    let len = u64::try_from(n).map_err(|_| rejected())?;
    let remaining = budget.checked_sub(16).ok_or_else(rejected)?;
    let plan = plan_strict(StrictFacts {
        kind: StrictKind::Inline,
        facts: Facts { static_len: Some(len), len, lifetime: Lifetime::Frame,
            ownership_proved: true, identity_observable: false,
            stack_remaining: remaining, heap_remaining: 0 },
        provided_inline: None, region_proved: false, allocation_allowed: false,
    }).map_err(|_| rejected())?;
    match plan {
        StrictPlacement::Frame { bytes } if bytes == len * 8 => Ok(n),
        _ => Err(rejected()),
    }
}
fn build(c:Closed)->R<TProgram> {
    let n=admit_scalar_frame(c.cells.len(), LOGICAL_FRAME_BYTES)?;
    let selector_slot=0;
    let scratch=n as u32+1;
    // Logical budget remains conservative: Boolean cells and swap scratch
    // are i32 locals, selector and checked index are i64. At n<=16 the
    // actual scalar payload is at most 84 bytes, below the 144-byte ceiling.
    let boolean_cells=c.boolean_cells;
    let cell_type=if boolean_cells { Type::Bool } else { Type::Int };
    let swap_scratch=if boolean_cells { scratch+1 } else { scratch };
    let cell_value=|v:i64| if boolean_cells {TE{e:TExpr::Bool(v==1),ty:Type::Bool}} else {num(v)};
    let cell_local=|i:u32| TE{e:TExpr::Local(i),ty:cell_type};
    let mut body:Vec<TStmt>=c.cells.iter().enumerate()
        .map(|(i,v)|TStmt::Set(i as u32+1,cell_value(*v))).collect();
    let mut prints=false;
    for op in c.ops {
        let (index,write)=match op {
            Op::Read(i)=>{prints=true;(i,None)},
            Op::Write(i,v)=>(i,Some(v)),
            Op::Sort { descending } => {
                // Reuse the existing scalar scratch; no additional logical
                // frame charge. Strict signed comparison keeps ties in order.
                let pred = if descending { BinOp::Lt } else { BinOp::Gt };
                for pass in 1..n {
                    for j in 0..n-pass {
                        let left=j as u32+1;
                        let right=left+1;
                        let condition=if boolean_cells {
                            let a=eq(cell_local(left),cell_value(if descending {0}else{1}));
                            let b=eq(cell_local(right),cell_value(if descending {1}else{0}));
                            TE{e:TExpr::Bin(BinOp::And,Box::new(a),Box::new(b)),ty:Type::Bool}
                        }else{TE{e:TExpr::Bin(pred,Box::new(local(left)),Box::new(local(right))),ty:Type::Bool}};
                        body.push(TStmt::If(vec![(condition,vec![
                            TStmt::Set(swap_scratch,cell_local(left)),
                            TStmt::Set(left,cell_local(right)),
                            TStmt::Set(right,cell_local(swap_scratch)),
                        ])],None));
                    }
                }
                continue;
            }
        };
        // Check once, before any observable output or write. Do not narrow
        // the original i64, and never select an unguarded default cell.
        body.push(TStmt::Set(scratch,checked(index,n,selector_slot)));
        let arms=(0..n).map(|i|{
            let action=match write {
                Some(v)=>TStmt::Set(i as u32+1,cell_value(v)),
                None=>print(cell_local(i as u32+1)),
            };
            (eq(local(scratch),num(i as i64)),vec![action])
        }).collect();
        body.push(TStmt::If(arms,Some(vec![TStmt::Unreachable])));
    }
    body.push(TStmt::Return(None));
    let mut locals=vec![cell_type;n];
    locals.push(Type::Int);
    if boolean_cells { locals.push(Type::Bool); }
    Ok(TProgram{
        funcs:vec![
            TFunc{name:c.selector,params:vec![],ret:Type::Int,locals:vec![],
                body:vec![TStmt::Return(Some(num(c.selected)))]},
            TFunc{name:"main".into(),params:vec![],ret:Type::Void,locals:vec![],
                body:vec![TStmt::Expr(TE{e:TExpr::Call(2,vec![TE{e:TExpr::Call(0,vec![]),ty:Type::Int}]),ty:Type::Void}),TStmt::Return(None)]},
            TFunc{name:"__atto_sequence_run".into(),params:vec![Type::Int],ret:Type::Void,locals,body}
        ],
        generators:vec![],tasks:vec![],task_main:false,main:1,
        imports:if prints{vec![if boolean_cells{Import::PrintBool}else{Import::PrintI64},Import::PrintNewline]}else{vec![]},
        data:vec![],heap:false,globals:vec![],actors:vec![],
        strings:false,guest_eh:false,raise_tag:false,catch_depth:false
    })
}
pub fn try_lower(tokens:&[Token])->R<Option<TProgram>> {
    let has_index=tokens.windows(2).any(|w|matches!((&w[0].tok,&w[1].tok),
        (Tok::Ident(_),Tok::LBracket)));
    let has_sequence=tokens.windows(2).any(|w|matches!((&w[0].tok,&w[1].tok),
        (Tok::Ident(s),Tok::Lt) if s=="Array") ||
        matches!((&w[0].tok,&w[1].tok),(Tok::Ident(s),Tok::LParen) if s=="tuple"));
    // Only the closed two-function, void-main lane is a candidate. A broader
    // shape must retain the ordinary compiler's existing diagnostics.
    let void_main=tokens.windows(6).any(|w|matches!(
        (&w[0].tok,&w[1].tok,&w[2].tok,&w[3].tok,&w[4].tok,&w[5].tok),
        (Tok::Ident(a),Tok::Ident(b),Tok::LParen,Tok::RParen,Tok::Colon|Tok::Arrow,Tok::Ident(c))
        if a=="fnc"&&b=="main"&&c=="void"));
    // Recovery is an independently checked existing Array profile. Reserve
    // its explicit control-flow tokens before choosing the closed scalar lane.
    // Never retry an invalid closed sequence after its parser has rejected it.
    let recovery = tokens.iter().any(|t| matches!(&t.tok,
        Tok::Ident(w) if matches!(w.as_str(), "try"|"catch"|"finally")));
    if recovery || !has_index||!has_sequence||!void_main { return Ok(None); }
    build(parse(&mut Cursor{tokens,at:0})?).map(Some)
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    #[test]
    fn logical_frame_admission_matches_closed_profile_budget() {
        let mut cases = 0;
        for n in 0..=MAX_CELLS+1 {
            for budget in 0..=LOGICAL_FRAME_BYTES+8 {
                let expected = (1..=MAX_CELLS).contains(&n) && (n as u64+2)*8 <= budget;
                assert_eq!(admit_scalar_frame(n,budget).ok(), expected.then_some(n));
                cases += 1;
            }
        }
        assert_eq!(cases, 2754);
        assert!(admit_scalar_frame(usize::MAX,u64::MAX).is_err());
        println!("CLOSED_SEQUENCE_PLACEMENT_PASS cases={cases} oversized_control=1");
    }
}

// Explicit closed profile: one pre-admitted private linear-memory slot.
// No exported pointer, no memory growth, no general slab allocator claim.
// The immutable host budget is an admission ceiling, not ownership authority.
pub(crate) fn emit_heap32(tokens:&[Token])->R<Vec<u8>> {
    use crate::wasm::{name,section,sleb,uleb};
    use crate::collection_storage_placement::{plan_strict,Facts,Lifetime,StrictFacts,StrictKind,StrictPlacement};
    let c=parse(&mut Cursor{tokens,at:0})?;
    // Sorting is currently qualified only for scalar locals. Do not
    // silently claim support in the separately admitted memory profile.
    if c.boolean_cells || c.ops.iter().any(|op| matches!(op,Op::Sort{..})) {
        return Err(denial(Pos::default()));
    }
    let n=c.cells.len();
    let bytes=(n*8) as u64;
    let placement=plan_strict(StrictFacts{
        kind:StrictKind::Inline,
        facts:Facts{static_len:Some(n as u64),len:n as u64,lifetime:Lifetime::Frame,
            ownership_proved:true,identity_observable:false,stack_remaining:0,heap_remaining:0},
        provided_inline:Some(128),region_proved:false,allocation_allowed:false,
    });
    if placement!=Ok(StrictPlacement::ProvidedInline{bytes}){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_PLACEMENT","invalid provided linear slot"));
    }
    fn i32c(out:&mut Vec<u8>,n:i32){out.push(0x41);sleb(out,i64::from(n));}
    fn i64c(out:&mut Vec<u8>,n:i64){out.push(0x42);sleb(out,n);}
    fn call(out:&mut Vec<u8>,f:u64){out.push(0x10);uleb(out,f);}
    fn scrub(out:&mut Vec<u8>,n:usize){
        for j in 0..n {
            i32c(out,(8+j*8) as i32);i64c(out,0);out.extend([0x37,3,0]);
        }
        i32c(out,0);out.extend([0x24,1]); // clear busy only after scrub
    }
    fn body(code:&mut Vec<u8>,b:Vec<u8>){uleb(code,b.len() as u64);code.extend(b);}
    let mut module=b"\0asm\x01\0\0\0".to_vec();
    // Types: printer, newline, external runner, closed runner.
    section(&mut module,1,vec![4,0x60,1,0x7e,0,0x60,0,0,0x60,1,0x7e,1,0x7f,0x60,0,1,0x7f]);
    let mut imports=vec![3];
    for (symbol,ty) in [("print_i64",0u64),("print_newline",1)]{
        name(&mut imports,"atto");name(&mut imports,symbol);imports.push(0);uleb(&mut imports,ty);
    }
    name(&mut imports,"atto");name(&mut imports,"sequence_heap32_budget");
    imports.extend([3,0x7f,0]); // immutable i32 import
    section(&mut module,2,imports);
    section(&mut module,3,vec![2,2,3]);
    section(&mut module,5,vec![1,1,1,1]); // exactly one private 64 KiB page
    section(&mut module,6,vec![1,0x7f,1,0x41,0,0x0b]); // busy, global index 1
    let mut exports=vec![2];
    name(&mut exports,"main");exports.extend([0,3]);
    name(&mut exports,"__atto_sequence_run");exports.extend([0,2]);
    section(&mut module,7,exports);
    let mut run=vec![1,1,0x7e]; // one i64 scratch local
    // Deny reentry or insufficient/invalid host budget without modifying memory.
    run.extend([0x23,1,0x23,0]);i32c(&mut run,bytes as i32);run.push(0x48); // signed lt
    run.extend([0x23,0]);i32c(&mut run,128);run.extend([0x4a,0x72,0x72,0x04,0x40]);
    i32c(&mut run,12);run.extend([0x0f,0x0b]);
    i32c(&mut run,1);run.extend([0x24,1]);
    for (j,v) in c.cells.iter().enumerate(){
        i32c(&mut run,(8+j*8) as i32);i64c(&mut run,*v);run.extend([0x37,3,0]);
    }
    for op in c.ops {
        let (idx,value)=match op{Op::Read(i)=>(i,None),Op::Write(i,v)=>(i,Some(v)),Op::Sort{..}=>return Err(denial(Pos::default()))};
        match idx{Index::Local=>run.extend([0x20,0]),Index::Literal(v)=>i64c(&mut run,v)}
        run.extend([0x21,1,0x20,1]);i64c(&mut run,0);run.push(0x53);
        run.extend([0x20,1]);i64c(&mut run,n as i64);run.extend([0x59,0x72,0x04,0x40]);
        scrub(&mut run,n);i32c(&mut run,10);run.extend([0x0f,0x0b]);
        // Only after signed i64 admission: lossless wrap, bounded byte offset.
        i32c(&mut run,8);run.extend([0x20,1,0xa7]);i32c(&mut run,3);run.extend([0x74,0x6a]);
        if let Some(v)=value{i64c(&mut run,v);run.extend([0x37,3,0]);}
        else{run.extend([0x29,3,0]);call(&mut run,0);call(&mut run,1);}
    }
    scrub(&mut run,n);i32c(&mut run,0);run.push(0x0b);
    let mut main=vec![0];i64c(&mut main,c.selected);call(&mut main,2);main.push(0x0b);
    let mut code=vec![2];body(&mut code,run);body(&mut code,main);section(&mut module,10,code);
    Ok(module)
}
