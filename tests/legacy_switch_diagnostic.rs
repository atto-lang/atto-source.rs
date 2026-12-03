//! Guard the legacy switch rejection without weakening malformed syntax checks.
use atto_compiler::compile;
#[test]
fn legacy_switch_remains_unsupported() {
    let src = include_str!("fixtures/fail/34-match.atto");
    assert_eq!(compile(src).unwrap_err().code, "E_UNSUPPORTED");
    let default_only = src.replace("    case 1 -> { return 1; }\n", "");
    assert_eq!(compile(&default_only).unwrap_err().code, "E_UNSUPPORTED");
    let malformed = src.replace("case 1", "nonsense 1");
    assert_eq!(compile(&malformed).unwrap_err().code, "E_SYNTAX");
}
