//! Assert that the production checker actually chooses the bounded mask,
//! not merely an equivalent comparison chain. Host compiler IR, not guest execution.
use atto_compiler::{ast::BinOp, check::{self, TE, TExpr, TStmt}, lexer, parser::Parser};

#[derive(Default, Debug)]
struct Counts {
    shifts: usize,
    ands: usize,
    comparisons: usize,
    arithmetic: usize,
}
fn inspect(e: &TE, counts: &mut Counts) {
    match &e.e {
        TExpr::Bin(op, a, b) => {
            match op {
                BinOp::LShr => counts.shifts += 1,
                BinOp::BitAnd => counts.ands += 1,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge =>
                    counts.comparisons += 1,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => counts.arithmetic += 1,
                _ => panic!("unexpected operator in membership predicate: {op:?}"),
            }
            inspect(a, counts);
            inspect(b, counts);
        }
        TExpr::Ternary(c, a, b) => {
            inspect(c, counts);
            inspect(a, counts);
            inspect(b, counts);
        }
        TExpr::Local(_) | TExpr::I64(_) | TExpr::Bool(_) => {}
        _ => panic!("unexpected membership expression: {:?}", e.e),
    }
}
fn first_condition(body: &[TStmt]) -> Option<&TE> {
    for statement in body {
        match statement {
            TStmt::If(arms, _) => return arms.first().map(|(condition, _)| condition),
            TStmt::Block(inner) => {
                if let Some(condition) = first_condition(inner) { return Some(condition); }
            }
            _ => {}
        }
    }
    None
}
fn verify(labels: &[i64], mask: bool) {
    let group = labels.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let source = format!("fnc classify(int v): int {{ do switch v over case {group}: return 42; default: return 17; end; }} pub fnc main(): int {{ return classify(0); }}");
    let program = Parser::new(lexer::lex(&source).expect("lex")).parse_program().expect("parse");
    let typed = check::check(&program).expect("check");
    let classify = typed.funcs.iter().find(|f| f.name == "classify").expect("classifier");
    let mut counts = Counts::default();
    inspect(first_condition(&classify.body).expect("checked dispatch condition"), &mut counts);
    assert_eq!(counts.arithmetic, 0, "{labels:?}: {counts:?}");
    if mask {
        assert_eq!((counts.shifts, counts.ands, counts.comparisons), (1, 3, 4), "{labels:?}: {counts:?}");
    } else {
        assert_eq!((counts.shifts, counts.ands, counts.comparisons), (0, 0, labels.len()), "{labels:?}: {counts:?}");
    }
}

#[test]
fn dense_group_selects_mask_and_small_or_wide_group_keeps_chain() {
    verify(&[0, 1, 2, 3, 4, 5, 6], false);
    verify(&[0, 1, 2, 3, 4, 5, 6, 7], true);
    verify(&[-64, -63, -31, -1, 0, 1, 32, 63], true);
    verify(&[-64, -63, -31, -1, 0, 1, 32, 64], false);
    verify(&[i64::MIN, i64::MIN+1, i64::MIN+7, i64::MIN+31,
             i64::MIN+63, i64::MIN+64, i64::MIN+95, i64::MIN+127], true);
    verify(&[i64::MAX-127, i64::MAX-126, i64::MAX-120, i64::MAX-96,
             i64::MAX-64, i64::MAX-63, i64::MAX-32, i64::MAX], true);
    verify(&[i64::MIN, -128, -64, 0, 64, 128, 256, i64::MAX], false);
    let dense: Vec<i64> = (0..64).map(|i| -64 + i * 2).collect();
    verify(&dense, true);
    println!("MASK_TYPED_IR_PASS optimized=5 fallback=3");
}
