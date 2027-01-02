//! Opt-in scalar-only identity wrapper elimination. No effect certificate.
use crate::{
    frontend::Expr,
    mir::{Function, Module},
};
use std::collections::{HashMap, HashSet};

// The checked effect traversal must run before this pass, bounding recursion.
fn contains_call(e: &Expr) -> bool {
    match e {
        Expr::Call { .. } => true,
        Expr::Integer(_) | Expr::Bool(_) | Expr::Name(_) => false,
        Expr::Negate(v) => contains_call(v),
        Expr::Add(a, b) | Expr::Subtract(a, b) | Expr::Multiply(a, b) | Expr::Equals(a, b) => {
            contains_call(a) || contains_call(b)
        }
        Expr::Conditional {
            condition,
            when_true,
            when_false,
        } => contains_call(condition) || contains_call(when_true) || contains_call(when_false),
    }
}
fn leaf(f: &Function) -> bool {
    !contains_call(&f.return_value) && f.locals.iter().all(|(_, e)| !contains_call(e))
}
fn rewrite(e: &mut Expr, targets: &HashMap<String, String>, count: &mut usize) {
    match e {
        Expr::Call { name, args } => {
            for arg in args {
                rewrite(arg, targets, count);
            }
            if let Some(target) = targets.get(name) {
                *name = target.clone();
                *count += 1;
            }
        }
        Expr::Negate(v) => rewrite(v, targets, count),
        Expr::Add(a, b) | Expr::Subtract(a, b) | Expr::Multiply(a, b) | Expr::Equals(a, b) => {
            rewrite(a, targets, count);
            rewrite(b, targets, count);
        }
        Expr::Conditional {
            condition,
            when_true,
            when_false,
        } => {
            rewrite(condition, targets, count);
            rewrite(when_true, targets, count);
            rewrite(when_false, targets, count);
        }
        Expr::Integer(_) | Expr::Bool(_) | Expr::Name(_) => {}
    }
}
// Resolve each candidate at most once. Cycles and paths ending at an opaque
// function fail closed, including paths entering a cycle from outside.
fn resolve_targets(
    direct: &HashMap<String, String>,
    leaves: &HashMap<&str, usize>,
) -> HashMap<String, String> {
    let mut memo: HashMap<String, Option<String>> = HashMap::new();
    for start in direct.keys() {
        let mut current = start.clone();
        let mut path = Vec::new();
        let mut seen = HashSet::new();
        let terminal = loop {
            if let Some(known) = memo.get(&current) {
                break known.clone();
            }
            if leaves.contains_key(current.as_str()) {
                break Some(current);
            }
            let Some(next) = direct.get(&current) else {
                break None;
            };
            if !seen.insert(current.clone()) {
                break None;
            }
            path.push(current);
            current = next.clone();
        };
        for symbol in path {
            memo.insert(symbol, terminal.clone());
        }
    }
    memo.into_iter()
        .filter_map(|(name, target)| target.map(|t| (name, t)))
        .collect()
}

// Private wrappers without locals must forward every formal exactly once,
// in its original order. Only chains ending in a leaf may be elided.
// Never cross an opaque wrapper, change argument expressions, or remove a
// function/export. The admitted MIR has scalar values only.
pub(crate) fn elide(module: &mut Module) -> Result<usize, String> {
    crate::effects::export_effect_ir_checked(module)?;
    let exports: HashSet<_> = module.exports.iter().map(|e| e.name.as_str()).collect();
    let leaves: HashMap<_, _> = module
        .functions
        .iter()
        .filter(|f| leaf(f))
        .map(|f| (f.symbol.as_str(), f.params.len()))
        .collect();
    let arities: HashMap<_, _> = module
        .functions
        .iter()
        .map(|f| (f.symbol.as_str(), f.params.len()))
        .collect();
    let mut direct = HashMap::new();
    for f in &module.functions {
        if f.exported
            || f.symbol == "main"
            || exports.contains(f.symbol.as_str())
            || !f.locals.is_empty()
        {
            continue;
        }
        let Expr::Call { name, args } = &f.return_value else {
            continue;
        };
        if arities.get(name.as_str()) != Some(&f.params.len()) || args.len() != f.params.len() {
            continue;
        }
        if args
            .iter()
            .zip(&f.params)
            .all(|(a, p)| matches!(a, Expr::Name(n) if n == p))
        {
            direct.insert(f.symbol.clone(), name.clone());
        }
    }
    let targets = resolve_targets(&direct, &leaves);
    let mut count = 0;
    for f in &mut module.functions {
        for (_, e) in &mut f.locals {
            rewrite(e, &targets, &mut count);
        }
        rewrite(&mut f.return_value, &targets, &mut count);
    }
    // Same bounded traversal after transformation; no certificate publication.
    crate::effects::export_effect_ir_checked(module)?;
    Ok(count)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rewrites_only_the_target_and_preserves_argument_ast() {
        let ast = crate::frontend::parse("fnc add(int a,int b):int{return a+b;} fnc wrap(int a,int b):int{return add(a,b);} pub fnc main():int{return wrap(40+1,1);}").unwrap();
        let mut m = crate::mir::lower(ast).unwrap();
        let prior = m.functions[2].return_value.clone();
        assert_eq!(elide(&mut m).unwrap(), 1);
        let Expr::Call { args: before, .. } = prior else {
            panic!("call")
        };
        let Expr::Call { name, args } = &m.functions[2].return_value else {
            panic!("call")
        };
        assert_eq!(name, "add");
        assert_eq!(args, &before);
        assert_eq!(m.functions.len(), 3);
        assert_eq!(elide(&mut m).unwrap(), 0);
    }
    #[test]
    fn denies_non_identity_effect_and_cycle_candidates() {
        let cases = [
            "fnc target(int a,int b):int{return a-b;} fnc wrap(int a,int b):int{return target(b,a);}",
            "fnc target(int a,int b):int{return a-b;} fnc wrap(int a,int b):int{return target(a,a);}",
            "fnc target(int a,int b):int{return a-b;} fnc wrap(int a,int b):int{const x:int=1;return target(a,b);}",
            "fnc target(int a,int b):int{return wrap(a,b);} fnc wrap(int a,int b):int{return target(a,b);}",
            "fnc target(int a,int b):int{return a-b;} pub fnc wrap(int a,int b):int{return target(a,b);}",
            "fnc target(int a,int b):int{return a-b;} fnc wrap(int a,int b):int{return target(a,1);}",
        ];
        for prefix in cases {
            let source = format!("{prefix} pub fnc main():int{{return wrap(40,2);}}");
            let mut m = crate::mir::lower(crate::frontend::parse(&source).unwrap()).unwrap();
            let before = m.functions.last().unwrap().return_value.clone();
            assert_eq!(elide(&mut m).unwrap(), 0, "{source}");
            assert_eq!(m.functions.last().unwrap().return_value, before);
        }
    }

    #[test]
    fn chain_resolution_is_transitive_and_idempotent() {
        let source = "fnc leaf(int a,int b):int{return a-b;} fnc w1(int a,int b):int{return leaf(a,b);} fnc w2(int a,int b):int{return w1(a,b);} fnc w3(int a,int b):int{return w2(a,b);} pub fnc main():int{return w3(44,2);}";
        let mut m = crate::mir::lower(crate::frontend::parse(source).unwrap()).unwrap();
        assert_eq!(elide(&mut m).unwrap(), 3);
        for f in &m.functions[1..] {
            let Expr::Call { name, .. } = &f.return_value else {
                panic!("call")
            };
            assert_eq!(name, "leaf");
        }
        assert_eq!(elide(&mut m).unwrap(), 0);
        assert_eq!(m.functions.len(), 5);
    }

    #[test]
    fn chain_resolution_respects_cycles_and_opaque_boundaries() {
        let direct = HashMap::from([
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "a".to_string()),
            ("incoming".to_string(), "a".to_string()),
            ("blocked".to_string(), "exported_wrapper".to_string()),
            ("safe".to_string(), "leaf".to_string()),
            ("outer".to_string(), "safe".to_string()),
            ("self_cycle".to_string(), "self_cycle".to_string()),
        ]);
        let leaves = HashMap::from([("leaf", 2)]);
        let result = resolve_targets(&direct, &leaves);
        assert_eq!(
            result,
            HashMap::from([
                ("safe".to_string(), "leaf".to_string()),
                ("outer".to_string(), "leaf".to_string()),
            ])
        );
        let source = "fnc leaf(int a,int b):int{return a-b;} pub fnc visible(int a,int b):int{return leaf(a,b);} fnc w(int a,int b):int{return visible(a,b);} pub fnc main():int{return w(44,2);}";
        let mut m = crate::mir::lower(crate::frontend::parse(source).unwrap()).unwrap();
        assert_eq!(elide(&mut m).unwrap(), 0);
    }
}
