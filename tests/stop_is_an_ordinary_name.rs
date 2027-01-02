//! `stop!` is the reserved operation. Bare `stop` is an ordinary name.
use atto_compiler::compile;

const SOURCE: &str = r#"
define class Range as
  pub final int stop;
  constructor(int stop) { self.stop = stop; }
  pub width(int start): int { return self.stop - start; }
end
define class Timer as
  pub stop(): int { return 1; }
end
fnc stop(int stop): int { return stop + 1; }
fnc count(int start, int stop): int {
  let int total = 0;
  for (let i = start; i < stop; i++) do
    set total <- total + 1;
  done
  return total;
}
pub fnc main(): int {
  val range = new Range(9);
  val timer = new Timer();
  let stop = count(2, 5);
  set stop <- stop + range.width(4);
  return stop + timer.stop();
}
"#;

#[test]
fn stop_names_values_callables_and_members() {
    let guest = compile(SOURCE).unwrap();
    // `stoq` was never reserved. Only the names in the debug section may differ.
    let other = compile(&SOURCE.replace("stop", "stoq")).unwrap();
    let renamed: Vec<u8> = {
        let mut bytes = other.clone();
        for i in 0..bytes.len().saturating_sub(3) {
            if &bytes[i..i + 4] == b"stoq" { bytes[i + 3] = b'p'; }
        }
        bytes
    };
    assert_ne!(guest, other);
    assert_eq!(guest, renamed);
}

#[test]
fn stop_call_statement_is_a_call() {
    let source = "fnc stop(): int { return 1; } pub fnc main(): int { stop(); return stop(); }";
    assert!(compile(source).is_ok());
}

#[test]
fn stop_operation_requires_the_bang() {
    let body = |statement: &str| format!("pub fnc main(): int {{ val worker = 1; {statement} return worker; }}");
    let bang = compile(&body("stop! worker;")).unwrap_err();
    assert_eq!(bang.code, "E_UNSUPPORTED");
    assert!(bang.message.contains("'stop!'"), "{}", bang.message);
    let bare = compile(&body("stop worker;")).unwrap_err();
    assert_eq!(bare.code, "E_SYNTAX");
    assert!(bare.message.contains("'stop!'"), "{}", bare.message);
    assert_eq!(compile(&body("stop!worker;")).unwrap_err().code, "E_BANG_KEYWORD_WHITESPACE");
}
