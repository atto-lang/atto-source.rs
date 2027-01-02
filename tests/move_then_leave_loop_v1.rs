//! A loop may move an object from outside if it cannot start again after that
//! (owner ruling 2027-01-01, atto-spec decisions/2027-01-01-move-and-leave-a-loop.md).
#[path = "support/run_cases.rs"]
mod run_cases;
use run_cases::*;

const PRELUDE: &str = "define class C as pub let int x = 1; end
fnc eat(rebind C c): int { return c.x; }
fnc look(rebind C c): int { return c.x; }
pub fnc main(): int { let mut C c = new C(); let int k = 0; ";

fn check_bodies(cases: &[(&'static str, Want, &str)]) {
    let cases: Vec<Case> = cases.iter().map(|(id, want, body)| {
        let source: &'static str = format!("{PRELUDE}{body} }}").leak();
        let want = match want { Runs(value) => Runs(*value), Rejected(code) => Rejected(code) };
        (*id, want, source)
    }).collect();
    check(&cases);
}

#[test]
fn a_move_that_leaves_the_loop_is_accepted() {
    check_bodies(&[
        ("break", Runs(13), "while k < 5 do set k <- k + 1; if k > 2 do set k <- k + eat(take! c) * 10; break; fi done return k;"),
        ("at-once", Runs(1), "while k < 5 do set k <- k + eat(take! c); break; done return k;"),
        ("loop", Runs(4), "loop do set k <- k + 1; if k eq 3 do set k <- k + eat(take! c); break; fi done return k;"),
        ("for", Runs(12), "for (let int i = 0; i < 5; set i <- i + 1) { if i eq 2 { set k <- i + eat(take! c) * 10; break; } } return k;"),
        ("return", Runs(31), "while k < 5 do set k <- k + 1; if k eq 3 do return k * 10 + eat(take! c); fi done return look(c);"),
        ("binding", Runs(3), "while k < 5 do set k <- k + 1; if k eq 2 do let mut C d = take! c; set k <- k + d.x; break; fi done return k;"),
        ("both-arms", Runs(2), "while k < 5 do set k <- k + 1; if k > 9 do set k <- eat(take! c); else set k <- k + eat(take! c); fi break; done return k;"),
        ("continue-elsewhere", Runs(4), "while k < 5 do set k <- k + 1; if k < 3 do continue; fi set k <- k + eat(take! c); break; done return k;"),
        ("inner-then-outer", Runs(2), "while k < 5 do while k < 5 do set k <- k + 1; set k <- k + eat(take! c); break; done break; done return k;"),
        ("inner-owner", Runs(5), "while k < 5 do let mut C d = new C(); while true do set k <- k + eat(take! d); break; done done return k;"),
    ]);
}

#[test]
fn a_move_that_another_iteration_can_see_is_refused() {
    let moved = || Rejected("E_MOVED");
    check_bodies(&[
        ("plain", moved(), "while k < 5 do set k <- k + eat(take! c); done return k;"),
        ("one-arm", moved(), "while k < 5 do set k <- k + 1; if k > 2 do set k <- k + eat(take! c); fi done return k;"),
        ("continue", moved(), "while k < 5 do set k <- k + 1; if k > 2 do set k <- k + eat(take! c); continue; fi break; done return k;"),
        ("break-in-one-arm", moved(), "while k < 5 do set k <- k + eat(take! c); if k > 2 do break; fi done return k;"),
        ("inner-break", moved(), "while k < 5 do while true do set k <- k + eat(take! c); break; done done return k;"),
        ("for", moved(), "for (let int i = 0; i < 5; set i <- i + 1) { set k <- k + eat(take! c); } return k;"),
        ("update", moved(), "for (let int i = 0; i < 5; set i <- i + eat(take! c)) { set k <- k + 1; } return k;"),
        ("condition", moved(), "while eat(take! c) > k do set k <- k + 1; done return k;"),
        ("caught-in-the-loop", moved(), "while k < 5 do set k <- k + 1; try { set k <- k + eat(take! c); throw new Error(\"x\"); } catch (e) { set k <- k + 1; } done return k;"),
    ]);
}

#[test]
fn the_object_counts_as_moved_after_the_loop() {
    check_bodies(&[
        ("use", Rejected("E_MOVED"), "while k < 5 do set k <- k + eat(take! c); break; done return look(c);"),
        ("use-in-one-arm", Rejected("E_MOVED"), "while k < 5 do set k <- k + 1; if k > 2 do set k <- k + eat(take! c); break; fi done return k + look(c);"),
        ("use-before-break", Rejected("E_MOVED"), "while k < 5 do set k <- k + eat(take! c); set k <- k + look(c); break; done return k;"),
        ("finally", Rejected("E_MOVED"), "while k < 5 do try { return eat(take! c); } finally { set k <- k + look(c); } done return k;"),
        ("new-value", Runs(3), "while k < 5 do set k <- k + 1; set k <- k + eat(take! c); break; done set c <- new C(); return k + look(c);"),
    ]);
}
