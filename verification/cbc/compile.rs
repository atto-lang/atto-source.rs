use std::io::{Read, Write};
fn main() {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).unwrap();
    match atto_compiler::compile(&s) {
        Ok(w) => std::io::stdout().write_all(&w).unwrap(),
        Err(e) => {
            eprintln!("{} {}", e.code, e.message);
            std::process::exit(2)
        }
    }
}
