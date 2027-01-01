//! `a <- b` borrows an object, copies a value, and `take!` moves (owner ruling
//! 2026-12-31, atto-spec decisions/2026-12-31-arrow-borrows.md).
//!
//! `LOCALS` and `FIELDS` are the programs of contracts/arrow-borrow-v1.json in
//! atto-platform-conformance, unchanged. `MORE` belongs to this compiler.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};
use Want::*;

enum Want {
    /// `main` returns this number.
    Runs(i64),
    /// Compilation stops with this code and emits nothing.
    Rejected(&'static str),
}
type Case = (&'static str, Want, &'static str);

/// Compile every case, then run the accepted ones in one Node.js process.
fn check(cases: &[Case]) {
    let mut wrong = Vec::new();
    let mut guests = String::new();
    for (id, want, source) in cases {
        match (want, compile(source)) {
            (Runs(value), Ok(wasm)) => {
                let hex = wasm.iter().fold(String::new(), |mut hex, byte| {
                    hex.push_str(&format!("{byte:02x}"));
                    hex
                });
                guests.push_str(&format!("{id} {value} {hex}\n"));
            }
            (Rejected(code), Err(error)) if error.code == *code => {}
            (Runs(_), Err(error)) => wrong.push(format!("{id}: must run, got {error}")),
            (Rejected(code), Ok(_)) => wrong.push(format!("{id}: must be rejected with {code}")),
            (Rejected(code), Err(error)) => wrong.push(format!("{id}: expected {code}, got {error}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    if guests.is_empty() { return; }
    let script = r#"
        const deny = () => { throw Error('unexpected host effect'); };
        let bad = 0, ran = 0;
        for (const line of require('node:fs').readFileSync(0, 'utf8').trim().split('\n')) {
            const [id, want, hex] = line.split(' ');
            const module = new WebAssembly.Module(Buffer.from(hex, 'hex'));
            const imports = {};
            for (const i of WebAssembly.Module.imports(module)) (imports[i.module] ??= {})[i.name] = deny;
            const guest = new WebAssembly.Instance(module, imports).exports;
            const got = guest.main();
            ran++;
            if (got !== BigInt(want) || (guest.panic_code && guest.panic_code.value !== 0)) {
                bad++; console.error(id + ': expected ' + want + ', got ' + got);
            }
        }
        if (bad) process.exit(1);
        console.log('ran ' + ran);
    "#;
    let mut node = Command::new("node").args(["-e", script])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(guests.as_bytes()).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.stdout, format!("ran {}\n", guests.lines().count()).as_bytes());
}

#[test]
fn contract_programs_about_locals() { check(LOCALS); }

/// `Shelf` holds an object in a field, which an ordinary class cannot do in
/// this compiler yet. When that changes, give these the contract's results.
#[test]
fn contract_programs_about_fields_are_not_supported_yet() { check(FIELDS); }

#[test]
fn loans_values_and_moves_in_harder_places() { check(MORE); }

#[test]
fn loans_where_paths_join() { check(JOINS); }

const LOCALS: &[Case] = &[
    ("int-copy", Runs(42), r#"pub fnc main(): int {
    let a = 0; let b = 21; set a <- b; set b <- 0; return a + 21;
}"#),
    ("bool-copy", Runs(42), r#"pub fnc main(): int {
    let a = false; let b = true; set a <- b; set b <- false; return a ? 42 : 1;
}"#),
    ("string-value-both-readable", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- t; return s eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("string-explicit-borrow-same", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- borrow! t; return s eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("string-value-independent-sets", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- t; set s <- "c"; set t <- "d"; return s eq "c" && t eq "d" ? 42 : 1;
}"#),
    ("string-value-source-set-later", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- t; set t <- "c"; return s eq "b" ? 42 : 1;
}"#),
    ("string-value-outlives-source", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; if true do let string t = "b"; set s <- t; fi return s eq "b" ? 42 : 1;
}"#),
    ("string-take-from-inner-scope", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; if true do let string t = "b"; set s <- take! t; fi return s eq "b" ? 42 : 1;
}"#),
    ("string-read-after-take", Rejected("E_MOVED"), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- take! t; return t eq "b" ? 42 : 1;
}"#),
    ("string-take-then-reinitialize", Runs(42), r#"pub fnc main(): int {
    let string prev = "a"; let string cur = "b"; set prev <- take! cur; set cur <- "c"; return prev eq "b" && cur eq "c" ? 42 : 1;
}"#),
    ("string-copy-is-independent", Runs(42), r#"pub fnc main(): int {
    let string s = "a"; let string t = "b"; set s <- copy! t; set t <- "c"; return s eq "b" ? 42 : 1;
}"#),
    ("object-borrow-both-readable", Runs(84), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- b; return a.value + b.value;
}"#),
    ("object-move-lender-while-borrowed", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- b; let c = take! b; return a.value + c.value;
}"#),
    ("object-write-lender-while-borrowed", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let mut b = new Parcel(); set a <- b; set b.value <- 1; return a.value;
}"#),
    ("object-write-through-borrow", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let mut a = new Parcel(); let b = new Parcel(); set a <- b; set a.value <- 1; return b.value;
}"#),
    ("object-explicit-borrow-same", Runs(84), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- borrow! b; return a.value + b.value;
}"#),
    ("object-borrow-ends-at-next-set", Runs(42), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let mut b = new Parcel(); set a <- b; set a <- new Parcel(); set b.value <- 1; return a.value;
}"#),
    ("object-borrow-outlives-lender", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); if true do let b = new Parcel(); set a <- b; fi return a.value;
}"#),
    ("object-take-from-inner-scope", Runs(42), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); if true do let b = new Parcel(); set a <- take! b; fi return a.value;
}"#),
    ("object-take-from-borrower", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- b; let c = take! a; return c.value;
}"#),
    ("object-take", Runs(42), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- take! b; return a.value;
}"#),
    ("object-read-after-take", Rejected("E_MOVED"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- take! b; return b.value;
}"#),
    ("object-take-then-reinitialize", Runs(84), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); let b = new Parcel(); set a <- take! b; set b <- new Parcel(); return a.value + b.value;
}"#),
    ("int-self-set", Rejected("E_OWNERSHIP"), r#"pub fnc main(): int {
    let a = 42; set a <- a; return a;
}"#),
    ("string-self-set", Rejected("E_OWNERSHIP"), r#"pub fnc main(): int {
    let string s = "a"; set s <- s; return s eq "a" ? 42 : 1;
}"#),
    ("object-self-take", Rejected("E_OWNERSHIP"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let a = new Parcel(); set a <- take! a; return a.value;
}"#),
    ("let-string-value-both-readable", Runs(42), r#"pub fnc main(): int {
    let string t = "b"; let string s <- t; return s eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("let-string-value-source-set-later", Runs(42), r#"pub fnc main(): int {
    let string t = "b"; let string s <- t; set t <- "c"; return s eq "b" ? 42 : 1;
}"#),
    ("let-object-borrow-both-readable", Runs(84), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- b; return a.value + b.value;
}"#),
    ("let-object-borrow-twice", Runs(84), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- b; let c <- b; return a.value + c.value;
}"#),
    ("let-object-borrow-from-const", Runs(42), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    const b = new Parcel(); let a <- b; return a.value;
}"#),
    ("let-object-take-from-borrower", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- b; let c <- take! a; return c.value;
}"#),
    ("let-object-set-lender-while-borrowed", Rejected("E_BORROW"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- b; set b <- new Parcel(); return a.value + b.value;
}"#),
    ("let-object-take", Runs(42), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- take! b; return a.value;
}"#),
    ("let-object-read-after-take", Rejected("E_MOVED"), r#"define class Parcel as
    pub let int value = 42;
end
pub fnc main(): int {
    let b = new Parcel(); let a <- take! b; return b.value;
}"#),
];

const FIELDS: &[Case] = &[
    ("field-object-plain-name", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let b = new Parcel(); set shelf.item <- b; return shelf.item.value;
}"#),
    ("field-string-plain-name", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let string t = "b"; set shelf.label <- t; return shelf.label eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("field-int-plain-name", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let n = 42; set shelf.count <- n; return shelf.count;
}"#),
    ("field-object-take", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let b = new Parcel(); set shelf.item <- take! b; return shelf.item.value;
}"#),
    ("field-object-read-after-take", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let b = new Parcel(); set shelf.item <- take! b; return b.value;
}"#),
    ("field-string-take", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let string t = "b"; set shelf.label <- take! t; return shelf.label eq "b" ? 42 : 1;
}"#),
    ("field-string-copy", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); let string t = "b"; set shelf.label <- copy! t; return shelf.label eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("field-fresh-value", Rejected("E_UNSUPPORTED_TYPE"), r#"define class Parcel as
    pub let int value = 42;
end
define class Shelf as
    pub let Parcel item = new Parcel();
    pub let string label = "a";
    pub let int count = 0;
end
pub fnc main(): int {
    let mut Shelf shelf = new Shelf(); set shelf.item <- new Parcel(); return shelf.item.value;
}"#),
];

const MORE: &[Case] = &[
    ("let-mut-borrows-then-owns", Runs(47), r#"define class Parcel as
  pub let int value = 42;
end
pub fnc main(): int {
  let mut b = new Parcel(); let mut Parcel a <- b; let int n = a.value; set a <- new Parcel(); set a.value <- 5; set b.value <- 42; return n + a.value;
}"#),
    ("let-mut-write-through-borrow", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
pub fnc main(): int {
  let b = new Parcel(); let mut Parcel a <- b; set a.value <- 1; return b.value;
}"#),
    ("let-mut-takes", Runs(1), r#"define class Parcel as
  pub let int value = 42;
end
pub fnc main(): int {
  let b = new Parcel(); let mut a <- take! b; set a.value <- 1; return a.value;
}"#),
    ("f-str", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let string t = "b"; set s.label <- t; let string u = s.label; return u eq "b" && t eq "b" ? 42 : 1;
}"#),
    ("f-int", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let n = 42; set s.count <- n; return s.count;
}"#),
    ("f-str-take", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let string t = "b"; set s.label <- take! t; let string u = s.label; return u eq "b" ? 42 : 1;
}"#),
    ("f-str-take-read", Rejected("E_MOVED"), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let string t = "b"; set s.label <- take! t; return t eq "b" ? 42 : 1;
}"#),
    ("f-str-copy", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let string t = "b"; set s.label <- copy! t; let string u = s.label; return u eq t ? 42 : 1;
}"#),
    ("f-plus", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); set s.count <- 40; set s.count += 1; set s.count++; return s.count;
}"#),
    ("f-method", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); s.put(42); return s.count;
}"#),
    ("f-field-source", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let r = new Shelf(); set s.count <- 42; set r.count <- s.count; return r.count;
}"#),
    ("f-nosuch", Rejected("E_UNBOUND"), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); set s.nope <- 1; return 1;
}"#),
    ("leaf-plain", Rejected("E_OWNERSHIP"), r#"define class Tag as
  pub val int value = 42;
end
define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub let Tag tag = new Tag();
end
pub fnc main(): int {
  let s = new Shelf(); let t = new Tag(); set s.tag <- t; return 1;
}"#),
    ("leaf-new", Runs(42), r#"define class Tag as
  pub val int value = 42;
end
define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub let Tag tag = new Tag();
end
pub fnc main(): int {
  let s = new Shelf(); set s.tag <- new Tag(); return s.tag.value;
}"#),
    ("if-set-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 42 do set a <- b; fi b.value = 1; return a.value;
}"#),
    ("if-end-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; if b.value == 1 do set a <- new Parcel(); fi b.value = 1; return a.value;
}"#),
    ("while-set-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do b.value = i; set a <- b; set i <- i + 1; done return a.value;
}"#),
    ("loop-body-own", Runs(42), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let i = 0; let n = 0; while i < 2 do let a = new Parcel(); set a <- b; set n <- n + a.value; set i <- i + 1; done return n / 2 == 42.0 ? 42 : n;
}"#),
    ("loop-body-loan-then-write", Runs(43), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let i = 0; let n = 0; while i < 2 do let a = new Parcel(); set a <- b; set n <- a.value; b.value = 43; set i <- i + 1; done return n;
}"#),
    ("change-through", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; a.change(); return b.value;
}"#),
    ("change-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; b.change(); return a.value;
}"#),
    ("poke-through", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; poke(borrow! mut a); return b.value;
}"#),
    ("poke-through2", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; poke(borrow! a); return b.value;
}"#),
    ("poke-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; poke(borrow! b); return a.value;
}"#),
    ("let-change-through", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; a.change(); return b.value;
}"#),
    ("let-poke-through", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; poke(borrow! a); return b.value;
}"#),
    ("let-write-through", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; a.value = 1; return b.value;
}"#),
    ("reborrow", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; let c <- a; return c.value;
}"#),
    ("return-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc give(Parcel b): Parcel { let a <- b; return a; }
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  return give(new Parcel()).value;
}"#),
    ("end-then-write", Runs(42), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; let x = a.value; b.value = 1; return x;
}"#),
    ("end-then-use", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; let x = a.value; b.value = 1; return a.value;
}"#),
    ("end-then-own-write", Runs(7), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; set a <- new Parcel(); a.value = 7; let bv = b.value; let av = a.value; return bv == 42 ? av : 1;
}"#),
    ("end-then-change", Runs(1), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; set a <- new Parcel(); a.change(); let bv = b.value; let av = a.value; return bv == 42 ? av : 2;
}"#),
    ("expired-then-own", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; let x = a.value; b.value = 1; set a <- new Parcel(); a.value = 7; return a.value;
}"#),
    ("let-then-own", Runs(7), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; set a <- new Parcel(); a.value = 7; let bv = b.value; let av = a.value; return bv == 42 ? av : 1;
}"#),
    ("switch-lender", Runs(42), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); set a <- b; set a <- c; b.value = 1; return a.value;
}"#),
    ("switch-lender-bad", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); set a <- b; set a <- c; c.value = 1; return a.value;
}"#),
    ("take-lender-into-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; set a <- take! b; return a.value;
}"#),
    ("take-moved-write", Runs(7), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- take! b; a.value = 7; return a.value;
}"#),
    ("set-take-write", Runs(7), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- take! b; a.value = 7; return a.value;
}"#),
    ("borrow-moved", Rejected("E_MOVED"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = take! b; set a <- b; return a.value;
}"#),
    ("take-in-loop", Rejected("E_MOVED"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do set a <- take! b; set i <- i + 1; done return a.value;
}"#),
    ("mut-loan-live", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let m = borrow! mut b; set a <- b; m.value = 3; return a.value;
}"#),
    ("lender-has-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c <- a; set a <- b; return c.value;
}"#),
    ("type-mismatch", Rejected("E_TYPE"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let a = new Parcel(); let s = new Shelf(); set a <- s; return 1;
}"#),
    ("const-target", Rejected("E_IMMUTABLE"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  const a = new Parcel(); let b = new Parcel(); set a <- b; return 1;
}"#),
    ("param-target", Rejected("E_IMMUTABLE"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc hold(rebind Parcel p): int { let b = new Parcel(); set p <- b; return p.value; }
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  return hold(new Parcel());
}"#),
    ("ternary-int", Runs(42), r#"pub fnc main(): int {
  let a = 0; let b = 42; set a <- b == 42 ? b : 1; return a;
}"#),
    ("float", Runs(42), r#"pub fnc main(): int {
  let a = 0.5; let b = 1.5; set a <- b; set b <- 9.0; return a == 1.5 ? 42 : 1;
}"#),
    ("enum", Runs(42), r#"define enum Color as
  Red
  Blue
end
pub fnc main(): int {
  let a = Color.Red; let b = Color.Blue; set a <- b; return a == Color.Blue && b == Color.Blue ? 42 : 1;
}"#),
    ("string-from-field", Runs(42), r#"define class Shelf as
  pub let string label = "a";
  pub let int count = 0;
  pub fnc put(mut self)(int n): void { set self.count <- n; }
end
pub fnc main(): int {
  let s = new Shelf(); let string t <- s.label; set s.label <- "z"; return t eq "a" ? 42 : 1;
}"#),
    ("int-loop", Runs(3), r#"pub fnc main(): int {
  let a = 0; let b = 3; while a < b do set a <- a + 1; done return a;
}"#),
    ("int-take-reset", Runs(42), r#"pub fnc main(): int {
  let a = 0; let b = 42; set a <- take! b; return a;
}"#),
    ("set-borrow-mut", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- borrow! mut b; return a.value;
}"#),
    ("copy-object", Runs(42), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- copy! b; b.value = 1; return a.value;
}"#),
    ("call-owned", Runs(42), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc mk(): Parcel { return new Parcel(); }
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a <- mk(); set a <- mk(); return a.value;
}"#),
    ("read-arg", Runs(84), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; return read(a) + read(b);
}"#),
    ("let-read-arg", Runs(84), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; return read(a) + read(b);
}"#),
    ("try-set", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); try { set a <- b; } finally { } b.value = 1; return a.value;
}"#),
    ("block-owner-outlive", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); if true do let b = new Parcel(); set a <- b; fi return a.value;
}"#),
    ("drop-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc read(Parcel p): int { return p.value; }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; drop! a; return b.value;
}"#),
    ("arr-let", Runs(42), r#"pub fnc main(): int {
  let b = [40, 2]; let a <- b; return a[0] + b[1];
}"#),
    ("arr-set", Runs(42), r#"pub fnc main(): int {
  let a = [1]; let b = [40, 2]; set a <- b; return a[0] + b[1];
}"#),
    ("arr-literal", Runs(42), r#"pub fnc main(): int {
  let a <- [40]; a.add(2); set a <- [41, 1]; return a[0] + a[1];
}"#),
    ("arr-take", Runs(42), r#"pub fnc main(): int {
  let a = [1]; let b = [40]; set a <- take! b; a.add(2); return a[0] + a[1];
}"#),
    ("arr-take-read", Rejected("E_MOVED"), r#"pub fnc main(): int {
  let a = [1]; let b = [40]; set a <- take! b; return b[0];
}"#),
    ("arr-write-lender", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [40]; let a <- b; b[0] = 1; return a[0];
}"#),
    ("arr-add-lender", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [40]; let a <- b; b.add(1); return a[0];
}"#),
    ("arr-write-borrower", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [40]; let a <- b; a[0] = 1; return b[0];
}"#),
    ("arr-add-borrower", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [40]; let a <- b; a.add(1); return b[0];
}"#),
    ("arr-set-write-borrower", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let a = [1]; let b = [40]; set a <- b; a[0] = 1; return b[0];
}"#),
    ("arr-set-add-borrower", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let a = [1]; let b = [40]; set a <- b; a.add(1); return b[0];
}"#),
    ("arr-loop-borrower", Runs(42), r#"pub fnc main(): int {
  let b = [40, 2]; let a <- b; let n = 0; for x in a { set n <- n + x; } return n;
}"#),
    ("arr-own-after-loan", Runs(42), r#"pub fnc main(): int {
  let a = [1]; let b = [40]; set a <- b; set a <- [2]; a.add(1); b.add(39); return a[0] + b[0];
}"#),
    ("arr-take-borrower", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [40]; let a <- b; let c <- take! a; return c[0];
}"#),
    ("arr-return-loan", Rejected("E_BORROW"), r#"fnc f(): Array<int> { let b = [1]; let a <- b; return a; }
pub fnc main(): int {
  return f()[0];
}"#),
    ("arr-in-array-loop", Runs(1), r#"pub fnc main(): int {
  let a = [1]; let b = [1, 2]; for x in b { set a <- b; } return a[0];
}"#),
    ("arr-change-in-own-loop", Rejected("E_BORROW"), r#"pub fnc main(): int {
  let b = [1, 2]; let a <- b; for x in a { b.add(x); } return b[0];
}"#),
];
const JOINS: &[Case] = &[
    ("both-arms-set", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); c.value = 1; if b.value == 42 do set a <- b; else set a <- c; fi return a.value;
}"#),
    ("both-arms-first-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); if b.value == 42 do set a <- b; else set a <- c; fi b.value = 1; return a.value;
}"#),
    ("both-arms-second-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); if b.value == 42 do set a <- b; else set a <- c; fi c.value = 1; return a.value;
}"#),
    ("both-arms-take-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); if b.value == 42 do set a <- b; else set a <- c; fi let d = take! c; return a.value;
}"#),
    ("both-arms-write-after-last-use", Runs(43), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); if b.value == 42 do set a <- b; else set a <- c; fi let n = a.value; b.value = 1; c.value = 0; return n + b.value;
}"#),
    ("one-arm-read", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); a.value = 1; if b.value == 42 do set a <- b; fi return a.value;
}"#),
    ("one-arm-write-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 1 do set a <- b; fi a.value = 7; return a.value;
}"#),
    ("one-arm-take-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 1 do set a <- b; fi let c = take! a; return c.value;
}"#),
    ("one-arm-lend-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 1 do set a <- b; fi let c <- a; return c.value;
}"#),
    ("one-arm-then-own", Runs(7), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 42 do set a <- b; fi set a <- new Parcel(); a.value = 7; b.value = 1; return a.value;
}"#),
    ("own-in-one-arm-write", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; if b.value == 42 do set a <- new Parcel(); fi a.value = 7; return a.value;
}"#),
    ("all-arms-end-loan", Runs(8), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let b = new Parcel(); let a <- b; if b.value == 42 do set a <- new Parcel(); else set a <- new Parcel(); fi a.value = 7; b.value = 1; return a.value + b.value;
}"#),
    ("arm-that-returns", Runs(7), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 1 do set a <- b; return a.value; fi a.value = 7; b.value = 1; return a.value;
}"#),
    ("lender-in-arm-not-read", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); if true do let b = new Parcel(); set a <- b; fi set a <- new Parcel(); return a.value;
}"#),
    ("lender-in-arm-read-inside", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let n = 0; if true do let b = new Parcel(); set a <- b; set n <- a.value; fi return n;
}"#),
    ("lender-in-one-arm", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let c = new Parcel(); if c.value == 1 do let b = new Parcel(); set a <- b; else set a <- c; fi return a.value;
}"#),
    ("nested-arms", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if true do if b.value == 42 do set a <- b; fi fi b.value = 1; return a.value;
}"#),
    ("moved-in-other-arm", Rejected("E_MOVED"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); if b.value == 42 do set a <- b; else let c = take! b; fi return b.value;
}"#),
    ("match-arms-set", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); c.value = 1; match b.value over on 42 -> { set a <- b; } on _ -> { set a <- c; } end return a.value;
}"#),
    ("match-arms-write-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); match b.value over on 42 -> { set a <- b; } on _ -> { set a <- c; } end c.value = 2; return a.value;
}"#),
    ("match-lender-in-arm", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); match 1 over on 1 -> { let b = new Parcel(); set a <- b; } on _ -> { } end return a.value;
}"#),
    ("while-set-read", Runs(84), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; let n = 0; while i < 2 do set a <- b; set n <- n + a.value; set i <- i + 1; done return n;
}"#),
    ("while-set-read-after", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); a.value = 1; let i = 0; while i < 2 do set a <- b; set i <- i + 1; done return a.value;
}"#),
    ("while-write-after", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do set a <- b; set i <- i + 1; done b.value = 1; return a.value;
}"#),
    ("while-write-borrower-first", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; set a <- b; set i <- i + 1; done return b.value;
}"#),
    ("while-ends-with-own", Runs(1), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; b.value = i; set a <- b; set i <- i + 1; set a <- new Parcel(); done return b.value;
}"#),
    ("while-lender-inside", Runs(84), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let i = 0; let n = 0; while i < 2 do let b = new Parcel(); set a <- b; set n <- n + a.value; set i <- i + 1; done return n;
}"#),
    ("while-lender-inside-read-after", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let i = 0; while i < 2 do let b = new Parcel(); set a <- b; set i <- i + 1; done return a.value;
}"#),
    ("while-lender-inside-read-first", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let i = 0; let n = 0; while i < 2 do set n <- n + a.value; let b = new Parcel(); set a <- b; set i <- i + 1; done return n;
}"#),
    ("while-sometimes-set-write", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do b.value = i; if i == 1 do set a <- b; fi set i <- i + 1; done return a.value;
}"#),
    ("break-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do set i <- i + 1; if i == 1 do set a <- b; break; fi done b.value = 1; return a.value;
}"#),
    ("break-with-loan-read", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); a.value = 1; loop { set a <- b; break; } return a.value;
}"#),
    ("break-from-inner-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); loop { let b = new Parcel(); set a <- b; break; } return a.value;
}"#),
    ("continue-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 3 do b.value = i; set i <- i + 1; if i == 1 do set a <- b; continue; fi set a <- new Parcel(); done return a.value;
}"#),
    ("for-body-loan", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); a.value = 1; for let i = 0; i < 2; set i <- i + 1 do set a <- b; done return a.value;
}"#),
    ("nested-loops", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do b.value = i; let j = 0; while j < 2 do set a <- b; set j <- j + 1; done set i <- i + 1; done return a.value;
}"#),
    ("nested-loops-read", Runs(168), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; let n = 0; while i < 2 do let j = 0; while j < 2 do set a <- b; set n <- n + a.value; set j <- j + 1; done set i <- i + 1; done return n;
}"#),
    ("try-set-read", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); a.value = 1; try { set a <- b; stop(1); } catch (Error e) { } return a.value;
}"#),
    ("try-throws-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); try { if b.value == 42 do set a <- b; stop(1); return 0; fi } catch (Error e) { b.value = 1; } return a.value;
}"#),
    ("try-throws-after-move", Rejected("E_MOVED"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let b = new Parcel(); try { if b.value == 42 do let c = take! b; throw new Error("x"); fi } catch (Error e) { return b.value; } return 1;
}"#),
    ("catch-gives-back-one-path", Rejected("E_MOVED"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let b = new Parcel(); try { let c = take! b; stop(0); } catch (Error e) { set b <- new Parcel(); } return b.value;
}"#),
    ("catch-write-lender-of-ended-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); set a <- b; try { stop(1); set a <- new Parcel(); } catch (Error e) { b.value = 1; } return a.value;
}"#),
    ("finally-write-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); try { set a <- b; } finally { b.value = 1; } return a.value;
}"#),
    ("finally-keeps-state", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); let n = 0; try { set a <- b; if a.value == 1 do let d = take! c; return 0; fi } finally { set n <- 1; }  return a.value + c.value - 42;
}"#),
    ("try-lender-inside", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); try { let b = new Parcel(); set a <- b; stop(1); } catch (Error e) { } return a.value;
}"#),
    ("array-either", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let Array<int> a = [1]; let Array<int> b = [42]; if b[0] == 42 do set a <- b; fi return a[0];
}"#),
    ("array-either-add", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let Array<int> a = [1]; let Array<int> b = [42]; if b[0] == 42 do set a <- b; fi b.add(1); return a[0];
}"#),
    ("while-lend-borrower-first", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do poke(borrow! a); set a <- b; set i <- i + 1; done return b.value;
}"#),
    ("while-cond-reads-borrower", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while a.value == 42 && i < 2 do b.change(); set a <- b; set i <- i + 1; done return b.value;
}"#),
    ("two-lenders-over-passes", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); let i = 0; while i < 3 do c.value = i; if i == 1 do set a <- b; elif i == 2 do set a <- c; fi set i <- i + 1; done return a.value;
}"#),
    ("nested-try-throws-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); try { try { if b.value == 42 do set a <- b; stop(1); return 1; fi } finally { } } catch (Error e) { b.value = 1; } return a.value;
}"#),
    ("try-around-loop-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); try { let i = 0; while i < 2 do set a <- b; stop(i); set i <- i + 1; set a <- new Parcel(); done } catch (Error e) { b.value = 1; } return a.value;
}"#),
    ("for-in-continue-with-loan", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let n = 0; for x in [1, 2] { set n <- n + a.value; b.value = x; if x == 1 do set a <- b; continue; fi } return n;
}"#),
    ("loop-in-loop-with-break", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; loop { b.value = i; if i == 2 do break; fi let j = 0; while j < 1 do set a <- b; set j <- j + 1; done set i <- i + 1; } return a.value;
}"#),
    ("one-arm-take-lender", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
  pub fnc change(mut self)(): void { self.value = 1; }
end
fnc poke(mut Parcel p): void { p.value = 1; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let c = new Parcel(); if b.value == 42 do set a <- b; fi set c <- take! b; return a.value + c.value;
}"#),
    ("loan-on-returning-path", Runs(87), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let k = 0; let i = 0; while i < 2 do set i <- i + 1; if k > 100 do set a <- b; return a.value; fi set k <- k + bump(borrow! a); done return k;
}"#),
    ("loan-on-breaking-path", Runs(43), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let k = 0; while true do if k > 0 do set a <- b; set a <- new Parcel(); break; fi set k <- bump(borrow! a); done return k;
}"#),
    ("loan-ended-in-same-arm", Runs(44), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do set i <- i + 1; if i > 5 do set a <- b; set a <- new Parcel(); fi done a.value = a.value + 2; return a.value;
}"#),
    ("loan-ended-before-continue", Runs(7), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = 7; set i <- i + 1; if i == 5 do set a <- b; set a <- new Parcel(); continue; fi done return a.value;
}"#),
    ("loan-kept-by-continue", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 3 do a.value = 7; set i <- i + 1; if i == 1 do set a <- b; continue; fi set a <- new Parcel(); done return b.value;
}"#),
    ("loan-left-by-inner-loop", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; set i <- i + 1; let j = 0; while j < 2 do set j <- j + 1; set a <- b; done done return b.value;
}"#),
    ("loan-left-by-inner-break", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; set i <- i + 1; loop { if i == 1 do set a <- b; break; fi set a <- new Parcel(); break; } done return b.value;
}"#),
    ("loan-ended-after-inner-loop", Runs(1), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; b.value = i; set i <- i + 1; let j = 0; while j < 2 do set j <- j + 1; set a <- b; done set a <- new Parcel(); done return b.value;
}"#),
    ("loan-from-inner-pass", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 3 do a.value = i; set i <- i + 1; let j = 0; while j < 2 do set j <- j + 1; if j == 2 do break; fi set a <- b; done done return b.value;
}"#),
    ("loan-kept-by-catch", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; try { set a <- b; stop(i); set a <- new Parcel(); } catch (Error e) { } set i <- i + 1; done return b.value;
}"#),
    ("loan-ended-by-both-outcomes", Runs(1), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; b.value = i; try { set a <- b; stop(i); set a <- new Parcel(); } catch (Error e) { set a <- new Parcel(); } set i <- i + 1; done return b.value;
}"#),
    ("loan-left-by-match", Rejected("E_BORROW"), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do a.value = i; match i over on 0 -> { set a <- b; } on _ -> { set a <- new Parcel(); } end set i <- i + 1; done return b.value;
}"#),
    ("cleanup-in-loop", Runs(42), r#"define class Parcel as
  pub let int value = 42;
end
fnc bump(mut Parcel p): int { p.value = p.value + 1; return p.value; }
fnc stop(int n): void { if n > 0 do throw new Error("stop"); fi }
pub fnc main(): int {
  let a = new Parcel(); let b = new Parcel(); let i = 0; while i < 2 do try { set a <- b; } finally { set i <- i + 1; } done return a.value;
}"#),
];
