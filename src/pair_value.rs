//! `Pair<V>`: a string key and one value, both fixed when the pair is made
//! (atto-spec language/pair-literals-and-bindings-v3.md).
//!
//! `const y := 5;` declares exactly what `const y = Pair.of("y", 5);` declares.
//! The checker sees each `Pair<V>` as a class that the compiler declares, as it
//! does for `Array<T>`, so a pair is lent, moved and returned like every other
//! object. Source cannot spell `<` in a class name, so nobody else can declare
//! one.

use crate::ast::*;
use crate::diag::Pos;
use crate::lexer::{Tok, Token};
use std::borrow::Cow;

const VALUES: [(&str, Type); 4] = [
    ("Pair<int>", Type::Int),
    ("Pair<float>", Type::Float),
    ("Pair<bool>", Type::Bool),
    ("Pair<string>", Type::Str),
];

/// The class of a new pair until the checker knows the type of its value.
pub const ANY: &str = "Pair<>";
pub const KEY: &str = "key";
pub const VALUE: &str = "value";

pub fn class_for(value: Type) -> Option<&'static str> {
    VALUES.iter().find(|(_, ty)| *ty == value).map(|(class, _)| *class)
}

/// The `Program::pairs` bit of a value type.
pub fn bit(value: Type) -> u8 {
    VALUES.iter().position(|(_, ty)| *ty == value).map_or(0, |i| 1 << i)
}

/// The bits a pair with this value needs. Every type, when only the checker
/// can tell.
pub fn bits_of(value: &Expr) -> u8 {
    match &value.kind {
        ExprKind::Int(_) => bit(Type::Int),
        ExprKind::Float(_) => bit(Type::Float),
        ExprKind::Bool(_) => bit(Type::Bool),
        ExprKind::Str(_) => bit(Type::Str),
        _ => (1 << VALUES.len()) - 1,
    }
}

/// The value type of a `Pair<V>` class.
pub fn value(class: &str) -> Option<Type> {
    VALUES.iter().find(|(name, _)| *name == class).map(|(_, ty)| *ty)
}

/// `:=` at `i`: two tokens with nothing between them.
pub fn separator(tokens: &[Token], i: usize) -> bool {
    let (Some(a), Some(b)) = (tokens.get(i), tokens.get(i + 1)) else { return false };
    a.tok == Tok::Colon && b.tok == Tok::Assign
        && a.pos.line == b.pos.line && a.pos.col.checked_add(1) == Some(b.pos.col)
}

/// Whether the source gives the name `Pair` to a type, a variable or an
/// import. The name then means that, and only `:=` still makes a built-in pair.
pub fn shadowed(tokens: &[Token]) -> bool {
    let is_pair = |t: &Token| matches!(&t.tok, Tok::Ident(name) if name == "Pair");
    // A use of the built-in name goes on with `.`, `(` or `<`.
    let named = (0..tokens.len().saturating_sub(1)).any(|i| is_pair(&tokens[i])
        && matches!(tokens[i + 1].tok, Tok::Assign | Tok::Colon | Tok::Comma | Tok::RParen | Tok::RBrace)
        // In `f(Pair := 5)` the name is only a key.
        && (!separator(tokens, i + 1) || i > 0 && matches!(&tokens[i - 1].tok,
            Tok::Ident(word) if matches!(word.as_str(), "const" | "val" | "let" | "mut"))));
    named || tokens.windows(2).any(|w| matches!((&w[0].tok, &w[1].tok), (Tok::Ident(word), Tok::Ident(name))
        if name == "Pair" && matches!(word.as_str(),
            "class" | "struct" | "record" | "enum" | "actor" | "interface" | "trait" | "type" | "newtype" | "denote")))
}

/// Declare the classes of `types`, the pairs this program may use.
pub fn install(program: Cow<'_, Program>, types: u8) -> Cow<'_, Program> {
    if types == 0 { return program; }
    let mut program = program.into_owned();
    program.classes.extend(VALUES.iter().filter(|(_, ty)| types & bit(*ty) != 0).map(|(class, ty)| declare(class, *ty)));
    Cow::Owned(program)
}

fn declare(class: &str, value: Type) -> ClassDecl {
    let pos = Pos { line: 1, col: 1 };
    let field = |name: &str, ty| Field {
        name: name.into(), pos, ty, visibility: FieldVisibility::Public,
        mode: FieldMode::Final, binding: FieldBinding::Final,
        implicit_binding: false, referent_mutable: false, init: None,
    };
    let param = |name: &str, ty| Param {
        receives: None, omittable: false, none_default: None, omission_default: None,
        name: name.into(), ty, mutable: false, pos,
    };
    let store = |name: &str| Stmt::FieldAssign {
        target: Expr { kind: ExprKind::SelfRef, pos }, field: name.into(),
        value: Expr { kind: ExprKind::Var(name.into()), pos }, arrow: false, pos,
    };
    ClassDecl {
        bases: Vec::new(), implements: Vec::new(), name: class.into(), pos, public: false,
        state_container: false,
        fields: vec![field(KEY, Type::Str), field(VALUE, value)],
        ctor: Some(Constructor {
            pos, params: vec![param(KEY, Type::Str), param(VALUE, value)],
            body: vec![store(KEY), store(VALUE)],
        }),
        methods: Vec::new(),
    }
}
