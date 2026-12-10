//! Opt-in closed scalar status ABI for the browser Wasm compiler.
//! Uses the ordinary lexer/parser and a deliberately separate, exhaustive
//! integer-only admission/lowering path. Does not relax the ordinary checker.
//! Export: atto_portable_status_v1([i64,i64]) -> (i32 status, i64 value).
//! On failure value is zero (not an output slot); callers commit only on 0.
//! No imports, memory, globals, allocation instructions, or guest exceptions.
use crate::{ast::{BinOp, Expr, ExprKind, Stmt, Type, UnOp}, diag::{Diagnostic, Pos}, lexer, parser::Parser, wasm::{name, section, sleb, uleb}};

fn denied(message: &'static str) -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, "E_PORTABLE_STATUS_V1", message)
}

struct Emit {
    code: Vec<u8>,
    params: u32,
    slots: u32,
    nodes: u32,
}
impl Emit {
    fn op(&mut self, op: u8) { self.code.push(op); }
    fn get(&mut self, slot: u32) { self.op(0x20); uleb(&mut self.code, slot.into()); }
    fn set(&mut self, slot: u32) { self.op(0x21); uleb(&mut self.code, slot.into()); }
    fn i64c(&mut self, n: i64) { self.op(0x42); sleb(&mut self.code, n); }
    fn i32c(&mut self, n: i64) { self.op(0x41); sleb(&mut self.code, n); }
    fn slot(&mut self) -> u32 {
        let slot = self.params + self.slots;
        self.slots += 1;
        slot
    }
    fn fail_if(&mut self, status: i64) {
        self.code.extend_from_slice(&[0x04, 0x40]); // if, empty block
        self.i32c(status);
        self.i64c(0);
        self.code.extend_from_slice(&[0x0f, 0x0b]); // return; end
    }
    fn equal_const(&mut self, slot: u32, n: i64) {
        self.get(slot); self.i64c(n); self.op(0x51);
    }
    fn div_overflow(&mut self, a: u32, b: u32) {
        self.equal_const(a, i64::MIN);
        self.equal_const(b, -1);
        self.op(0x71);
        self.fail_if(1);
    }
    fn constant(&mut self, n: i64) -> u32 {
        let r = self.slot();
        self.i64c(n); self.set(r); r
    }
    fn expr(&mut self, e: &Expr, depth: u32) -> Result<u32, Diagnostic> {
        self.nodes += 1;
        if self.nodes > 256 || depth > 32 { return Err(denied("expression budget")); }
        match &e.kind {
            ExprKind::Int(Some(n)) => Ok(self.constant(i64::try_from(*n).map_err(|_| denied("integer literal"))?)),
            ExprKind::Var(n) if self.params == 2 && n == "a" => Ok(0),
            ExprKind::Var(n) if self.params == 2 && n == "b" => Ok(1),
            ExprKind::Unary(UnOp::Neg, x) => {
                if matches!(&x.kind, ExprKind::Int(None)) {
                    return Ok(self.constant(i64::MIN));
                }
                let a = self.expr(x, depth + 1)?;
                self.equal_const(a, i64::MIN); self.fail_if(1);
                let r = self.slot();
                self.i64c(0); self.get(a); self.op(0x7d); self.set(r);
                Ok(r)
            }
            ExprKind::Unary(UnOp::Plus, x) => self.expr(x, depth + 1),
            ExprKind::Binary(op, x, y) => {
                if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) {
                    return Err(denied("unsupported scalar operator"));
                }
                // Every child finishes in a local. An exceptional return from
                // the left child precedes evaluation of the right child.
                let a = self.expr(x, depth + 1)?;
                let b = self.expr(y, depth + 1)?;
                let r = self.slot();
                match op {
                    BinOp::Add | BinOp::Sub => {
                        self.get(a); self.get(b); self.op(if *op == BinOp::Add { 0x7c } else { 0x7d }); self.set(r);
                        self.get(a); self.get(if *op == BinOp::Add { r } else { b }); self.op(0x85);
                        self.get(if *op == BinOp::Add { b } else { a }); self.get(r); self.op(0x85);
                        self.op(0x83); self.i64c(0); self.op(0x53); self.fail_if(1);
                    }
                    BinOp::Mul => {
                        // Guard the only signed division overflow in the
                        // multiplication verifier, and skip division for zero.
                        self.equal_const(a, -1); self.equal_const(b, i64::MIN);
                        self.op(0x71); self.fail_if(1);
                        self.get(a); self.get(b); self.op(0x7e); self.set(r);
                        self.get(a); self.op(0x50); self.op(0x45); // a != 0
                        self.code.extend_from_slice(&[0x04, 0x40]);
                        self.get(r); self.get(a); self.op(0x7f); self.get(b);
                        self.op(0x52); self.fail_if(1);
                        self.op(0x0b);
                    }
                    BinOp::Div => {
                        self.get(b); self.op(0x50); self.fail_if(2);
                        self.div_overflow(a, b);
                        self.get(a); self.get(b); self.op(0x7f); self.set(r);
                    }
                    _ => return Err(denied("unsupported scalar operator")),
                }
                Ok(r)
            }
            _ => Err(denied("unsupported expression")),
        }
    }
}

pub fn compile(source: &str) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > 4096 { return Err(denied("source budget")); }
    let source = source.trim();
    let (params, expression) = if let Some(e) = source.strip_prefix("pub fnc main(): int { return ") {
        (0u32, e)
    } else if let Some(e) = source.strip_prefix("pub fnc main(int a, int b): int { return ") {
        (2u32, e)
    } else { return Err(denied("exact scalar entry signature required")); };
    let expression = expression.strip_suffix("; }").ok_or_else(|| denied("exact return required"))?;
    if expression.is_empty() || expression.len() > 1024 ||
        !expression.bytes().all(|b| b.is_ascii_digit() || b" +-*/()ab".contains(&b)) ||
        expression.contains("//") || expression.contains("/*") || expression.contains("*/") {
        return Err(denied("restricted scalar expression required"));
    }
    // Bound lexical parentheses as well as AST depth: redundant grouping
    // can disappear from the AST after the ordinary parser runs.
    let mut nesting = 0u32;
    for b in expression.bytes() {
        if b == b'(' {
            nesting += 1;
            if nesting > 32 { return Err(denied("parentheses budget")); }
        } else if b == b')' {
            nesting = nesting.checked_sub(1).ok_or_else(|| denied("unmatched parenthesis"))?;
        }
    }
    if nesting != 0 { return Err(denied("unmatched parenthesis")); }
    let program = Parser::new(lexer::lex(source)?).parse_program()?;
    if program.funcs.len() != 1 || !program.classes.is_empty() || !program.enums.is_empty() ||
        !program.actors.is_empty() || program.actor_interface.is_some() ||
        !program.type_names.is_empty() || !program.array_types.is_empty() {
        return Err(denied("unexpected declaration"));
    }
    let f = &program.funcs[0];
    if f.name != "main" || f.ret != Type::Int || f.is_generator || f.is_suspending ||
        f.declared_effects.is_some() || f.params.len() != params as usize ||
        f.params.iter().enumerate().any(|(i,p)| p.ty != Type::Int ||
            p.name != ["a", "b"][i] || p.mutable || p.omittable ||
            p.none_default.is_some() || p.omission_default.is_some()) {
        return Err(denied("unexpected entry type"));
    }
    let [Stmt::Return(Some(e), _)] = f.body.as_slice() else { return Err(denied("one scalar return required")); };
    let mut emit = Emit { code: Vec::new(), params, slots: 0, nodes: 0 };
    let result = emit.expr(e, 0)?;
    emit.i32c(0); emit.get(result); emit.op(0x0b);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    let mut types = vec![1, 0x60, params as u8];
    types.extend(std::iter::repeat(0x7e).take(params as usize));
    types.extend_from_slice(&[2, 0x7f, 0x7e]);
    section(&mut module, 1, types);
    section(&mut module, 3, vec![1, 0]);
    let mut exports = vec![1];
    name(&mut exports, "atto_portable_status_v1");
    exports.extend_from_slice(&[0, 0]);
    section(&mut module, 7, exports);
    let mut body = Vec::new();
    if emit.slots == 0 { body.push(0); }
    else { body.push(1); uleb(&mut body, emit.slots.into()); body.push(0x7e); }
    body.extend(emit.code);
    let mut code = vec![1]; uleb(&mut code, body.len() as u64); code.extend(body);
    section(&mut module, 10, code);
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_status_source_budget() {
        let src = "pub fnc main(): int { return 42; }";
        assert!(compile(src).is_ok());
        let exact = format!("{src}{}", " ".repeat(4096 - src.len()));
        assert!(compile(&exact).is_ok());
        assert_eq!(compile(&(exact + " ")).unwrap_err().code, "E_PORTABLE_STATUS_V1");
    }
}
