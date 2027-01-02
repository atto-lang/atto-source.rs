//! The hosted std policy units are compiler-owned pure Atto. Importing them must
//! never consult the caller's files or add HTTP or filesystem host imports.
use atto_compiler::{compile, compile_with_imports};
use std::path::Path;

const POSITIVE: &str = r#"
import module http_response_policy from "atto.std/http_response_policy";
import module fs_api_policy from "atto.std/fs_api_policy";
import module fs_io_policy from "atto.std/fs_io_policy";
pub fnc main(): int {
  if !http_response_policy.http_status_success(200) do return 1; fi
  if http_response_policy.http_get_status_may_have_body(204) do return 2; fi
  if !fs_api_policy.fs_open_options_valid(true, false, false, false, false, false) do return 3; fi
  if fs_io_policy.fs_io_next_chunk(10, 4, 8) != 4 do return 4; fi
  if fs_api_policy.fs_copy_fits_budget(4, 2, 6, 9, 10) do return 5; fi
  return 42;
}
"#;

#[test]
fn policy_units_compile_without_host_io_imports() {
    let wasm = compile(POSITIVE).expect("policy units compile");
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(wasm, compile(POSITIVE).unwrap(), "deterministic bytes");
    for module in [&b"atto_fs_v1"[..], b"atto_http_v1"] {
        assert!(!wasm.windows(module.len()).any(|w| w == module));
    }
}

#[test]
fn policy_units_never_consult_the_source_loader() {
    let mut requests = 0;
    let wasm = compile_with_imports(POSITIVE, Path::new("project/main.atto"), |_| {
        requests += 1;
        Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "no guest files"))
    }).unwrap();
    assert_eq!(requests, 0);
    assert_eq!(wasm, compile(POSITIVE).unwrap());
}

#[test]
fn runtime_io_members_and_unknown_units_reject() {
    for source in [
        r#"import module http_response_policy from "atto.std/http_response_policy";
pub fnc main(): int { return http_response_policy.get(1); }"#,
        r#"import module fs_api_policy from "atto.std/fs_api_policy";
pub fnc main(): int { return fs_api_policy.read_file(1); }"#,
        r#"import module fs_api_policy from "atto.std/fs_api_policy";
pub fnc main(): int { return fs_api_policy.open(1); }"#,
        r#"import module absent from "atto.std/absent"; pub fnc main(): int { return 42; }"#,
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}
