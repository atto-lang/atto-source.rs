//! `--pthreads=N`: how many threads the compiler itself may use, 1 to 256, with
//! 4 as the default. The output is the same for every N. This compiler does all
//! its work on one thread, so it is within every limit. It still refuses a bad
//! count, so a command line means the same for every Atto compiler.
use std::ffi::OsString;

const DEFAULT: usize = 4;
const MAX: usize = 256;

/// Removes `--pthreads=N` from the arguments before any `--`, wherever it is.
pub fn take(args: &mut Vec<OsString>) -> Result<usize, String> {
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let mut found = Vec::new();
    let mut index = 0;
    args.retain(|arg| {
        let text = arg.to_string_lossy();
        let option = index < end && (text == "--pthreads" || text.starts_with("--pthreads="));
        index += 1;
        if option {
            found.push(text.strip_prefix("--pthreads=").and_then(count));
        }
        !option
    });
    match found.as_slice() {
        [] => Ok(DEFAULT),
        [Some(threads)] => Ok(*threads),
        [None] => Err(format!("E_PTHREADS: expected --pthreads=N with N from 1 to {MAX}")),
        _ => Err("E_PTHREADS: --pthreads was given more than once".into()),
    }
}

/// Plain decimal digits only: no sign, space or leading zero.
fn count(text: &str) -> Option<usize> {
    if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|threads| *threads <= MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> (Result<usize, String>, Vec<OsString>) {
        let mut args = args.iter().map(OsString::from).collect();
        (take(&mut args), args)
    }

    #[test]
    fn reads_and_removes_the_option() {
        assert_eq!(parse(&["a.atto"]).0, Ok(DEFAULT));
        for threads in [1, 2, 5, 256] {
            let option = format!("--pthreads={threads}");
            for args in [[&option, "a.atto"], ["a.atto", &option]] {
                let (found, rest) = parse(&args);
                assert_eq!(found, Ok(threads));
                assert_eq!(rest, ["a.atto"]);
            }
        }
        assert_eq!(parse(&["--", "--pthreads=x"]).0, Ok(DEFAULT));
    }

    #[test]
    fn refuses_bad_counts() {
        for text in ["", "0", "257", "-1", "+5", "05", " 5", "5.0", "four", "99999999999999999999"] {
            assert!(parse(&[&format!("--pthreads={text}")]).0.is_err(), "{text}");
        }
        assert!(parse(&["--pthreads", "5"]).0.is_err());
        assert!(parse(&["--pthreads=2", "--pthreads=2"]).0.is_err());
    }
}
