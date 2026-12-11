//! Report-only explicit-export scalar header pilot. Not a complete interface,
//! an importable header, ABI certificate, proof, or cache admission witness.
//! Uses the production lexer, parser, visibility resolver and compiler.
use atto_compiler::{ast::Type, lexer, parser::Parser, visibility_lower};
use std::io::{Read, Write};
use std::process::ExitCode;

fn scalar(t: Type, result: bool) -> Result<&'static str, String> {
    match t {
        Type::Int => Ok("int"),
        Type::Bool => Ok("bool"),
        Type::Void if result => Ok("void"),
        _ => Err("unsupported scalar signature type".into()),
    }
}

fn ident(s: &str) -> bool {
    let mut b = s.bytes();
    s.len() <= 96
        && b.next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn generate(source: &str) -> Result<String, String> {
    if source.len() > atto_compiler::SOURCE_CAP || source.contains('\0') || source.starts_with('\u{feff}') {
        return Err("invalid bounded source".into());
    }
    // Reject expanded libraries: dependency identity is outside this pilot.
    if atto_compiler::library::expand(source).map_err(|e| e.to_string())? != source {
        return Err("library expansion requires a complete interface profile".into());
    }
    let tokens = lexer::lex(source).map_err(|e| e.to_string())?;
    let mut visibility = visibility_lower::lower(tokens).map_err(|e| e.to_string())?;
    let ast = Parser::new(visibility.tokens).parse_program().map_err(|e| e.to_string())?;
    visibility_lower::resolve_exports(&mut visibility.exports, &ast).map_err(|e| e.to_string())?;
    if visibility.exports.is_empty() || !ast.classes.is_empty() || !ast.enums.is_empty()
        || !ast.actors.is_empty() || ast.actor_interface.is_some() || !ast.array_types.is_empty() {
        return Err("explicit-export scalar file required".into());
    }
    // Require admission by both the ordinary checker and compiler. This pilot
    // intentionally pays full codegen cost; early publication is future work.
    let typed = atto_compiler::check::check(&ast).map_err(|e| e.to_string())?;
    atto_compiler::compile(source).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for e in &visibility.exports {
        if e.kind != "fnc" || e.visibility != visibility_lower::Visibility::Public || !ident(&e.name) {
            return Err("unsupported export identity or visibility".into());
        }
        let f = ast.funcs.iter().find(|f| f.name == e.name).ok_or("missing declaration")?;
        if f.is_generator || f.is_suspending || f.is_pure || f.declared_effects.is_some()
            || f.params.iter().any(|p| p.mutable || p.omittable || p.none_default.is_some() || p.omission_default.is_some()) {
            return Err("explicit effects or non-positional parameters require a richer profile".into());
        }
        let params = f.params.iter().map(|p| scalar(p.ty, false)).collect::<Result<Vec<_>,_>>()?;
        let ret = scalar(f.ret, true)?;
        // Check the source signature agrees with a unique checked function.
        let matches = typed.funcs.iter().filter(|t| t.name == f.name
            && t.ret == f.ret && t.params.len() == f.params.len()
            && t.params.iter().zip(&f.params).all(|(a,b)| *a == b.ty)).count();
        if matches != 1 { return Err("no unique checked signature".into()); }
        rows.push((e.name.clone(), params.len(), format!("pub fnc {}({}): {};\n", e.name, params.join(", "), ret)));
    }
    rows.sort();
    let mut out = String::from("// atto-header-scalar-report-v1\n// Explicit exports only; effects and ownership NOT represented.\n// Diagnostic projection; NOT importable or authoritative.\n");
    for (_, _, row) in rows { out.push_str(&row); }
    Ok(out)
}

fn main() -> ExitCode {
    // Read stdin, emit only after a complete successful report; no filesystem
    // cache or file-path authority in the pilot.
    let mut source = String::new();
    if std::io::stdin().lock().take((atto_compiler::SOURCE_CAP + 1) as u64)
        .read_to_string(&mut source).is_err() {
        eprintln!("invalid UTF-8 or input read failure");
        return ExitCode::from(2);
    }
    match generate(&source) {
        Ok(report) => match std::io::stdout().lock().write_all(report.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::from(2),
        },
        Err(e) => { eprintln!("{e}"); ExitCode::from(1) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "export pub fnc add;\nfnc add(int x): int { return x + 1; }\npub fnc main(): int { return add(41); }";
    #[test]
    fn source_to_report() {
        let report = generate(A).unwrap();
        assert!(report.contains("pub fnc add(int): int;"));
        assert!(!report.contains("return"));
        assert!(!report.contains("main("));
    }
    #[test]
    fn private_body_edit_is_invariant() {
        assert_eq!(generate(A).unwrap(), generate(&A.replace("x + 1", "x + 2")).unwrap());
    }
    #[test]
    fn rejects_missing_export_and_bad_type() {
        assert!(generate(&A.replace("export pub fnc add;", "")).is_err());
        assert!(generate(&A.replace("return x + 1;", "return true;")).is_err());
        assert!(generate(&A.replace("export pub fnc add;", "export pub fnc absent;")).is_err());
        assert!(generate(&A.replace("export pub fnc add;", "export pub[pkg] fnc add;")).is_err());
    }
    #[test]
    fn canonical_export_order_and_parameter_order() {
        let a = "export pub fnc zebra; export pub fnc alpha; fnc zebra(int x, bool y): int { return x; } fnc alpha(): int { return 42; } pub fnc main(): int { return alpha(); }";
        let b = a.replace("export pub fnc zebra; export pub fnc alpha;", "export pub fnc alpha; export pub fnc zebra;");
        let c = a.replace("int x, bool y", "bool y, int x");
        let report = generate(a).unwrap();
        assert_eq!(report, generate(&b).unwrap());
        assert_ne!(report, generate(&c).unwrap());
        assert!(report.find("pub fnc alpha(").unwrap() < report.find("pub fnc zebra(").unwrap());
    }
    #[test]
    fn comment_changes_and_oversize() {
        assert_eq!(generate(A).unwrap(), generate(&format!("// unrelated comment\n{A}")).unwrap());
        assert!(generate(&" ".repeat(atto_compiler::SOURCE_CAP + 1)).is_err());
    }
    #[test]
    fn bounded_identity_and_types() {
        assert!(ident("a_1"));
        assert!(!ident("1a"));
        assert!(!ident("x\ny"));
        assert!(!ident(&"a".repeat(97)));
        assert!(scalar(Type::Void, false).is_err());
        assert!(scalar(Type::Str, true).is_err());
    }
}
