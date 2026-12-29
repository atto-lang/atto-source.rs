//! Opt-in output completeness check for straight-line shared class loans in main.
//! Trusts the compiler frontend and typed program. The wire is diagnostic evidence.
//! Constructor bodies, heap layout, source refinement and codegen safety are out of scope.
use crate::check::{TExpr, TProgram, TStmt};
use crate::loan_binding_census::{self as census, Binding, Kind};
use crate::{ast::Type, Diagnostic, Pos};

fn deny(reason: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_LOAN_CENSUS", reason)
}

/// Enumerate class-local assignments before consulting the captured issue list.
/// An unexplained move or alias is outside this restricted profile.
fn check_inventory(p: &TProgram, bindings: &[Binding]) -> Result<(), Diagnostic> {
    let main = p.funcs.get(p.main as usize).ok_or_else(|| deny("missing main"))?;
    let mut expected = Vec::new();
    for (issue, stmt) in main.body.iter().enumerate() {
        if let TStmt::Set(alias, value) = stmt {
            if let TExpr::Local(owner) = &value.e {
                if matches!(value.ty, Type::Class(_)) {
                    expected.push((issue, *alias, *owner));
                }
            }
        }
    }
    if expected.is_empty() || bindings.iter().any(|b| b.kind != Kind::SharedClass)
        || !expected.into_iter().eq(bindings.iter().map(|b| (b.issue, b.alias, b.owner)))
    {
        return Err(deny("shared loan inventory differs from typed assignments"));
    }
    Ok(())
}

/// Emit Wasm and ATTO_LOAN_CFG_V1 evidence from one ordinary compiler invocation.
/// The checked program is captured before the census guard is consumed.
pub fn compile(source: &str) -> Result<(Vec<u8>, String), Diagnostic> {
    if source.len() > crate::SOURCE_CAP {
        return Err(deny("source budget"));
    }
    let guard = census::Guard::begin()?;
    let expanded = crate::library::expand(source)?;
    if expanded != source {
        return Err(deny("closed source only"));
    }
    let mut typed = None;
    let wasm = crate::compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let p = typed.ok_or_else(|| deny("typed program unavailable"))?;
    let bindings = census::reconcile(&p, guard.finish()?)?;
    check_inventory(&p, &bindings)?;
    let wire = census::export_shared_class_wire(&p, &bindings)?;
    Ok((wasm, wire))
}

/// The consumer chooses the source independently. Rebuild both outputs and
/// compare every byte, including row order, repeated uses, ends and successors.
/// This check requires the same compiler and settings. It grants no proof status.
pub fn check_outputs(source: &str, wasm: &[u8], wire: &[u8]) -> Result<(), Diagnostic> {
    if wire.is_empty() || wire.len() > 1_048_576 {
        return Err(deny("wire size"));
    }
    let (expected_wasm, expected_wire) = compile(source)?;
    if expected_wire.as_bytes() != wire {
        return Err(deny("incomplete or changed loan evidence"));
    }
    if expected_wasm != wasm {
        return Err(deny("changed Wasm output"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = "define class C as pub let int x = 21; end pub fnc main(): int { val c = new C(); val v = borrow! c; return v.x + v.x; }";

    #[test]
    fn compiled_wasm_and_complete_wire_agree() {
        let (wasm, wire) = compile(SOURCE).unwrap();
        assert_eq!(wasm, crate::compile(SOURCE).unwrap());
        assert!(wasm.starts_with(b"\0asm"));
        assert!(wire.contains("|I|2|1|"));
        assert!(wire.contains("|2:1,2:1|"));
        assert!(wire.contains("|E|2|1|"));
        check_outputs(SOURCE, &wasm, wire.as_bytes()).unwrap();
    }

    #[test]
    fn every_row_and_repeated_use_are_required() {
        let (wasm, wire) = compile(SOURCE).unwrap();
        for row in wire.lines().filter(|row| row.starts_with("P|")) {
            let omitted = wire.replacen(&format!("{row}\n"), "", 1);
            assert!(check_outputs(SOURCE, &wasm, omitted.as_bytes()).is_err());
        }
        for altered in [
            wire.replace("2:1,2:1", "2:1"),
            wire.replace("|I|2|1|", "|I|2|3|"),
            wire.replace("|E|2|1|", "|E|3|1|"),
            format!("{wire}END\n"),
        ] {
            assert_ne!(altered, wire);
            assert!(check_outputs(SOURCE, &wasm, altered.as_bytes()).is_err());
        }
        assert!(check_outputs(SOURCE, &wasm[1..], wire.as_bytes()).is_err());
        assert!(check_outputs(&SOURCE.replace("21", "22"), &wasm, wire.as_bytes()).is_err());
    }

    #[test]
    fn simultaneous_loss_of_both_producer_lists_is_detected() {
        let guard = census::Guard::begin().unwrap();
        let source = SOURCE.replace("return v.x + v.x;", "val w = borrow! c; return v.x + w.x;");
        let mut typed = None;
        crate::compile_inner_mode(&source, None, false, false, Some(&mut typed)).unwrap();
        let p = typed.unwrap();
        let mut record = guard.finish().unwrap();
        assert_eq!(record.bindings.len(), 2);
        check_inventory(&p, &record.bindings).unwrap();
        record.bindings.pop();
        record.source_issues.pop();
        assert!(check_inventory(&p, &record.bindings).is_err());
        record.bindings.clear();
        record.source_issues.clear();
        assert!(check_inventory(&p, &record.bindings).is_err());
    }

    #[test]
    fn unsupported_programs_do_not_receive_evidence() {
        assert!(compile("pub fnc main(): int { return 0; }").is_err());
        assert!(compile(&SOURCE.replace("val c =", "let c =").replace("borrow! c", "borrow! mut c")).is_err());
        assert!(compile(&SOURCE.replace("return v.x + v.x;", "return missing;")).is_err());
        assert!(compile(SOURCE).is_ok());
    }
}
