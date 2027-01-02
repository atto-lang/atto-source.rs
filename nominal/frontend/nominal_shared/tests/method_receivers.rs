//! Receivers of class methods in the frontend copied from atto-source.cranelift.
//! Its tests/nominal_receivers.rs has the full set and runs the programs; these
//! cases check that the copy LLVM code is generated from has the same rules.
use atto_nominal_source::parse;

fn counter(bump: &str) -> String {
    format!(
        "define class Counter as
           pub let int count = 0;
           {bump}
           pub twice(int by): void {{ self.bump(by); self.bump(by); return; }}
         end
         fnc look(Counter c): int {{ return c.count; }}
         pub fnc main(): int {{ val mut c = new Counter(); c.twice(21); return look(c); }}"
    )
}

#[test]
fn every_receiver_form_may_write() {
    for bump in [
        "pub bump(int by): void { set self.count <- self.count + by; return; }",
        "pub bump(mut self)(int by): void { set self.count <- self.count + by; return; }",
        "pub bump(mut self, int by): void { set self.count <- self.count + by; return; }",
        "pub bump(mut this)(int by): void { set this.count <- this.count + by; return; }",
    ] {
        let source = counter(bump);
        parse(&source, &[]).unwrap_or_else(|error| panic!("{source}\n{error}"));
        // The write is found through `twice`, so a read-only loan can't call it.
        let through_loan = source.replace("return c.count;", "c.twice(1); return 0;");
        assert!(parse(&through_loan, &[]).is_err(), "{through_loan}");
    }
}

#[test]
fn a_receiver_is_checked_and_written_once() {
    for bump in [
        "pub bump(self)(int by): void { set self.count <- by; return; }",
        "pub bump(this)(int by): void { set this.count <- by; return; }",
        "pub bump(mut this)(int by): void { set self.count <- by; return; }",
        "pub bump(mut self)(mut self)(int by): void { return; }",
        "pub bump(mut this)(mut self, int by): void { return; }",
        "pub bump(int by): void { return; } pub bump(mut this)(int by): void { return; }",
    ] {
        assert!(parse(&counter(bump), &[]).is_err(), "{bump}");
    }
}
