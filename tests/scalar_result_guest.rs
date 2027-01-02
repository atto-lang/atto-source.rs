//! `Result<T,E>` with every pair of scalar types, run as real Wasm guests.
use atto_compiler::compile;
use std::fmt::Write as _;
use std::io::Write;
use std::process::{Command, Stdio};

/// A type, a value of it and a different value of it.
const SCALARS: [(&str, &str, &str); 4] = [
    ("int", "7", "8"),
    ("bool", "true", "false"),
    ("float", "0.5", "1.5"),
    ("string", "\"yes\"", "\"no\""),
];

/// Runs every program in one Node process. Each `main` must return 42.
fn run_guests(programs: &[(String, String)]) {
    let mut input = String::new();
    for (name, source) in programs {
        let wasm = compile(source).unwrap_or_else(|e| panic!("{name}: {e}\n{source}"));
        input.push_str(name);
        input.push('\t');
        for byte in wasm {
            write!(input, "{byte:02x}").unwrap();
        }
        input.push('\n');
    }
    let script = r#"
      const lines = require('node:fs').readFileSync(0, 'utf8').trim().split('\n');
      const forbidden = () => { throw Error('unexpected host call'); };
      (async () => {
        let bad = 0;
        for (const line of lines) {
          const [name, hex] = line.split('\t');
          try {
            const {instance} = await WebAssembly.instantiate(Buffer.from(hex, 'hex'), {
              atto: {print_i64: forbidden, print_bool: forbidden, print_str: forbidden,
                print_newline: forbidden, actor_spawn: forbidden, actor_send: forbidden}
            });
            const got = instance.exports.main();
            if (got !== 42n) throw Error('main returned ' + got);
          } catch (e) { bad++; console.error(name + ': ' + e); }
        }
        if (bad) process.exitCode = 1;
      })();
    "#;
    let mut child = Command::new("node").arg("-e").arg(script)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node is required to run Wasm guests");
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// One program for each pair of an Ok type and an Err type.
fn for_each_pair(program: impl Fn([&str; 3], [&str; 3]) -> String) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for ok in SCALARS {
        for err in SCALARS {
            all.push((format!("Result<{},{}>", ok.0, err.0),
                program([ok.0, ok.1, ok.2], [err.0, err.1, err.2])));
        }
    }
    all
}

#[test]
fn match_gives_the_payload_of_each_variant() {
    run_guests(&for_each_pair(|[t, good, _], [e, bad, _]| format!(
        "fnc pick(bool ok): Result<{t},{e}> {{ if ok then return Ok({good}); fi return Err({bad}); }}
pub fnc main(): int {{
  match pick(true) over
    on Ok(v) -> {{ if v != {good} then return 1; fi }}
    on Err(e) -> {{ return 2; }}
  end
  match pick(false) over
    on Ok(v) -> {{ return 3; }}
    on Err(e) -> {{ if e != {bad} then return 4; fi }}
  end
  if !pick(true).is_ok() || !pick(false).is_err() then return 5; fi
  return 42;
}}")));
}

#[test]
fn question_mark_gives_the_value_or_returns_the_same_error() {
    run_guests(&for_each_pair(|[t, good, other], [e, bad, _]| format!(
        "fnc pick(bool ok): Result<{t},{e}> {{ if ok then return Ok({good}); fi return Err({bad}); }}
fnc relay(bool ok): Result<{t},{e}> {{
  val {t} v = pick(ok)?;
  if v != {good} then return Ok({other}); fi
  return Ok(v);
}}
pub fnc main(): int {{
  if relay(true).unwrap_or({other}) != {good} then return 1; fi
  match relay(false) over
    on Ok(v) -> {{ return 2; }}
    on Err(e) -> {{ if e != {bad} then return 3; fi }}
  end
  return 42;
}}")));
}

/// The module needs its error tag although nothing else in it can throw.
#[test]
fn unwrap_may_be_the_only_thing_that_throws() {
    run_guests(&for_each_pair(|[t, good, _], [e, ..]| format!(
        "fnc make(): Result<{t},{e}> {{ return Ok({good}); }}
pub fnc main(): int {{
  if make().unwrap() != {good} then return 1; fi
  return 42;
}}")));
}

#[test]
fn a_failed_unwrap_is_thrown_to_the_caller() {
    run_guests(&for_each_pair(|[t, ..], [e, bad, _]| format!(
        "fnc make(): Result<{t},{e}> {{ return Err({bad}); }}
fnc unpack(): {t} {{ return make().unwrap(); }}
pub fnc main(): int {{
  val Result<{t},Error> r = trap! unpack();
  match r over
    on Ok(v) -> {{ return 1; }}
    on Err(e) -> {{ if e.message != \"called Result::unwrap() on an Err value\" then return 2; fi }}
  end
  return 42;
}}")));
}

#[test]
fn a_message_names_both_types() {
    for (want, source) in [
        ("Result<bool,string>", "fnc f(): Result<bool,string> { return Some(1); } pub fnc main(): int { return 0; }"),
        ("Result<string,float>", "fnc f(): Result<string,float> { return Ok(\"a\"); } pub fnc main(): int { val x = trap! f(); return 0; }"),
    ] {
        let error = compile(source).expect_err("must be refused");
        assert!(error.message.contains(want), "{error}");
    }
}
