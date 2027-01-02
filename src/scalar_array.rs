//! `Array<int>`, `Array<float>`, `Array<bool>` and `Array<string>`.
//!
//! The checker sees each of them as a class that the compiler declares, so an
//! array is lent, moved, copied and returned by the rules for every other
//! object. Source cannot spell `<` in a class name, so nobody else can declare
//! one. `check::scalar_arrays` writes the bodies of its methods.

use crate::ast::*;
use crate::diag::Pos;
use crate::lexer::{Tok, Token};
use std::borrow::Cow;

const ELEMENTS: [(&str, &str, Type); 4] = [
    ("int", "Array<int>", Type::Int),
    ("float", "Array<float>", Type::Float),
    ("bool", "Array<bool>", Type::Bool),
    ("string", "Array<string>", Type::Str),
];

/// Every array type, for a literal whose element type only the checker knows.
pub const ALL: u8 = (1 << ELEMENTS.len()) - 1;

/// The method an `a[i] = v` statement calls. Source cannot spell this name.
pub const STORE: &str = "[]=";

/// Byte offsets of the fields. `data` is the address of the first cell.
pub const SIZE: u32 = 0;
pub const CAPACITY: u32 = 8;
pub const DATA: u32 = 16;

/// The class name and the `Program::scalar_arrays` bit of an element type.
pub fn class_of(element: &str) -> Option<(&'static str, u8)> {
    ELEMENTS.iter().position(|(n, ..)| *n == element).map(|i| (ELEMENTS[i].1, 1 << i))
}

pub fn class_for(element: Type) -> Option<&'static str> {
    ELEMENTS.iter().find(|(_, _, ty)| *ty == element).map(|(_, class, _)| *class)
}

pub fn element(class: &str) -> Option<Type> {
    ELEMENTS.iter().find(|(_, name, _)| *name == class).map(|(.., ty)| *ty)
}

/// Whether the source names an array type and every one it names is one of
/// these. Layout arrays and arrays of objects have their own paths.
pub fn only_scalar(tokens: &[Token]) -> bool {
    let mut any = false;
    tokens.windows(4).filter(|w| matches!(&w[0].tok, Tok::Ident(n) if n == "Array") && w[1].tok == Tok::Lt)
        .inspect(|_| any = true)
        .all(|w| matches!(&w[2].tok, Tok::Ident(n) if class_of(n).is_some()) && w[3].tok == Tok::Gt)
        && any
}

/// Declare the classes of `types`, the array types this program uses.
pub fn install(program: &Program, types: u8) -> Cow<'_, Program> {
    if types == 0 { return Cow::Borrowed(program); }
    let mut program = program.clone();
    for (i, (_, class, element)) in ELEMENTS.iter().enumerate() {
        if types & (1 << i) != 0 { program.classes.push(declare(class, *element)); }
    }
    Cow::Owned(program)
}

fn declare(class: &str, element: Type) -> ClassDecl {
    let pos = Pos { line: 1, col: 1 };
    let field = |name: &str, visibility| Field {
        name: name.into(), pos, ty: Type::Int, visibility,
        mode: FieldMode::Final, binding: FieldBinding::Final,
        implicit_binding: false, referent_mutable: false,
        init: Some(Expr { kind: ExprKind::Int(Some(0)), pos }),
    };
    let param = |name: &str, ty| Param {
        receives: None, omittable: false, none_default: None, omission_default: None,
        name: name.into(), ty, mutable: false, pos,
    };
    let method = |name: &str, changes, params, ret| Method {
        mutable_receiver: changes, readonly_receiver: !changes, override_member: false,
        name: name.into(), pos, public: true, is_static: false, params, ret, body: Vec::new(),
    };
    let mut methods = vec![
        method("get", false, vec![param("index", Type::Int)], element),
        method("set", true, vec![param("index", Type::Int), param("value", element)], Type::Void),
        method("add", true, vec![param("value", element)], Type::Void),
    ];
    // The options that this compiler can hold.
    let option = match element { Type::Int => Some(Type::OptionInt), Type::Str => Some(Type::OptionStr), _ => None };
    methods.extend(option.map(|ret| method("get_copy", false, vec![param("index", Type::Int)], ret)));
    ClassDecl {
        bases: Vec::new(), implements: Vec::new(), name: class.into(), pos, public: false,
        state_container: false, ctor: None,
        fields: vec![
            field("size", FieldVisibility::Public),
            field("capacity", FieldVisibility::Private),
            field("data", FieldVisibility::Private),
        ],
        methods,
    }
}
