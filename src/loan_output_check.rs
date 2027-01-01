//! Opt-in output completeness check for straight-line shared class loans in main.
//! Trusts the compiler frontend and typed program. The wire is diagnostic evidence.
//! Constructor bodies, heap layout, source refinement and codegen safety are out of scope.
use crate::{Diagnostic, Pos};
use crate::compile_with_shared_class_loan_wire as compile;

fn deny(reason: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_LOAN_CENSUS", reason)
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
    fn omission_with_repaired_header_is_detected() {
        let (wasm, wire) = compile(SOURCE).unwrap();
        let mut lines: Vec<_> = wire.lines().map(str::to_owned).collect();
        let index = lines.iter().position(|line| line.contains("|E|2|1|")).unwrap();
        lines.remove(index);
        let count = lines.iter().filter(|line| line.starts_with("P|")).count();
        lines[1] = format!("F|main|1|{count}");
        for (i, line) in lines.iter_mut().skip(2).take(count).enumerate() {
            let mut fields: Vec<_> = line.split('|').map(str::to_owned).collect();
            fields[1] = (i+1).to_string();
            fields[7] = if i+1 == count { "-".into() } else { (i+2).to_string() };
            *line = fields.join("|");
        }
        let altered = lines.join("\n") + "\n";
        assert!(check_outputs(SOURCE, &wasm, altered.as_bytes()).is_err());
    }

    #[test]
    fn unsupported_programs_do_not_receive_evidence() {
        assert!(compile("pub fnc main(): int { return 0; }").is_err());
        assert!(compile(&SOURCE.replace("val c =", "let c =").replace("borrow! c", "borrow! mut c")).is_err());
        assert!(compile(&SOURCE.replace("return v.x + v.x;", "return missing;")).is_err());
        assert!(compile(SOURCE).is_ok());
    }
}
