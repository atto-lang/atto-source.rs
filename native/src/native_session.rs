// The native session profile is explicitly enabled by the trusted host.
// No project manifest selects a compiler executable or authorizes a worker.
use std::{ffi::OsString, path::Path, process::Command};

const DENIED: &str = "E_NATIVE_DENIED";
const INVALID: &str = "E_NATIVE_SOURCE";

fn checked(args: &[OsString]) -> Result<(String, String), &'static str> {
    let [flag, profile, package, symbol, digest, file] = args else {
        return Err(DENIED);
    };
    let digest = digest.to_str().ok_or(DENIED)?;
    if flag != "--native-session-v1"
        || profile != "regular"
        || package != "archive_store"
        || symbol != "session_blocking"
        || digest.len() != 64
        || !digest.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        || !Path::new(file).is_absolute()
        || !file.to_str().is_some_and(|s| s.ends_with(".atto"))
    {
        return Err(DENIED);
    }
    let checker = std::env::var_os("ATTO_SESSION_CHECKER").ok_or(DENIED)?;
    if !Path::new(&checker).is_absolute() {
        return Err(DENIED);
    }
    let out = Command::new(checker)
        .env_clear()
        .args(args)
        .output()
        .map_err(|_| INVALID)?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(INVALID);
    }
    let bytes = out.stdout.strip_suffix(b"\n").ok_or(INVALID)?;
    if !valid_plan(bytes) {
        return Err(INVALID);
    }
    Ok((
        digest.to_owned(),
        String::from_utf8(bytes.to_vec()).map_err(|_| INVALID)?,
    ))
}

fn valid_plan(bytes: &[u8]) -> bool {
    if !(6..=195).contains(&bytes.len()) || bytes.len() % 3 != 0 {
        return false;
    }
    let mut live = false;
    for (i, step) in bytes.chunks_exact(3).enumerate() {
        if !step[1].is_ascii_digit() || !step[2].is_ascii_digit() {
            return false;
        }
        let index = usize::from((step[1] - b'0') * 10 + step[2] - b'0');
        match step[0] {
            b'a' if index == 0 => (),
            b'p' if !live && index == 0 => live = true,
            b'c' if live && index == 0 => live = false,
            b's' if !live => return false,
            b's' | b'v' | b'r' if index < i && matches!(bytes[3 * index], b'a' | b's' | b'v') => {
                if step[0] == b'r' {
                    return (i + 1) * 3 == bytes.len();
                }
            }
            _ => return false,
        }
    }
    false
}

#[test]
fn checked_plan_boundaries() {
    for valid in ["a00r00", "p00a00s01c00r02", "a00v00r01"] {
        assert!(valid_plan(valid.as_bytes()));
    }
    for invalid in [
        "",
        "r00",
        "a00s00r01",
        "p00a00s00r02",
        "p00p00a00r02",
        "a00r00r00",
        "a00c00r00",
        "a01r00",
        "a00r01",
        "a00r0x",
        "a00r00\n",
    ] {
        assert!(!valid_plan(invalid.as_bytes()), "{invalid}");
    }
    assert!(valid_plan(format!("{}r63", "a00".repeat(64)).as_bytes()));
    assert!(!valid_plan(format!("{}r64", "a00".repeat(65)).as_bytes()));
}

pub fn emit(args: &[OsString]) -> Result<Vec<u8>, String> {
    let (digest, plan) = checked(args)?;
    super::native_object::emit("archive_store", "session_blocking", &digest, Some(&plan))
}
