//! Explicit host-only qualification target for the legacy scalar MIR.
//! The browser crate does not directly declare these modules.
//! No native object generation, Wasm guest execution, or AOT claim.
#[path = "../../src/frontend.rs"]
pub mod frontend;
#[path = "../../src/mir.rs"]
pub mod mir;
#[path = "../../src/ref_layout.rs"]
pub mod ref_layout;

#[cfg(test)]
mod boundary_oracle {
    use super::{frontend, mir};

    // Avoid relying on whether the lexer can represent an unsigned 2^63 token.
    fn literal(x: i64) -> String {
        if x == i64::MIN {
            "(-9223372036854775807 - 1)".to_owned()
        } else {
            format!("({x})")
        }
    }

    fn assert_admission(expression: &str, exact: i128) {
        let source = format!("fnc f(): int {{ return {expression}; }}");
        let parsed = frontend::parse(&source)
            .unwrap_or_else(|e| panic!("parse failure: {source}: {e}"));
        let result = mir::lower(parsed);
        let fits = (i64::MIN as i128..=i64::MAX as i128).contains(&exact);
        if fits {
            assert!(result.is_ok(), "unexpected rejection: {source}");
        } else {
            assert_eq!(result.unwrap_err().class, "checked_overflow", "{source}");
        }
    }

    #[test]
    fn signed_i64_boundary_admission_against_widened_oracle() {
        let values = [
            i64::MIN, i64::MIN + 1, -(1_i64 << 62), -3037000500,
            -3037000499, -2, -1, 0, 1, 2, 3037000499,
            3037000500, 1_i64 << 62, i64::MAX - 1, i64::MAX,
        ];
        for a in values {
            assert_admission(&format!("-{}", literal(a)), -(a as i128));
            for b in values {
                let (x, y) = (literal(a), literal(b));
                assert_admission(&format!("{x} + {y}"), a as i128 + b as i128);
                assert_admission(&format!("{x} - {y}"), a as i128 - b as i128);
                assert_admission(&format!("{x} * {y}"), a as i128 * b as i128);
            }
        }
    }
}
