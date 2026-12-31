//! Per-unit front-end reuse (atto-spec proposals/incremental-compilation-unit-
//! boundaries-v1, example alpha/beta/users): an implementation-only edit to one
//! unit recomputes only that unit's header and body lexing, and every warm or
//! edited build is byte-identical to a clean (memo-disabled) build.
use atto_compiler::linker::{compile_linked, set_unit_frontend_memo, unit_frontend_misses, LinkUnit};

const ALPHA: &str = "pub fnc alpha(): int { return 1; }\n";
const BETA: &str = "pub fnc beta(): int { return 2; }\n";
const MAIN: &str = "import fnc alpha from \"./alpha/alpha.atto\";\nimport fnc beta from \"./beta/beta.atto\";\npub fnc main(): int { return alpha() + beta(); }\n";

fn units<'a>(alpha: &'a str) -> [LinkUnit<'a>; 3] {
    [
        LinkUnit { path: "src/main.atto", package: "app@1.0.0", source: MAIN },
        LinkUnit { path: "src/alpha/alpha.atto", package: "app@1.0.0", source: alpha },
        LinkUnit { path: "src/beta/beta.atto", package: "app@1.0.0", source: BETA },
    ]
}

fn clean(alpha: &str) -> Vec<u8> {
    set_unit_frontend_memo(false);
    let out = compile_linked("src/main.atto", &units(alpha)).expect("clean build");
    set_unit_frontend_memo(true);
    out
}

fn delta(alpha: &str) -> (Vec<u8>, (u64, u64)) {
    let (h0, b0) = unit_frontend_misses();
    let out = compile_linked("src/main.atto", &units(alpha)).expect("incremental build");
    let (h1, b1) = unit_frontend_misses();
    (out, (h1 - h0, b1 - b0))
}

#[test]
fn edit_to_one_unit_recomputes_only_that_unit_and_matches_clean_build() {
    let edited = "pub fnc alpha(): int { return 40; }\n";
    // Clean references first: toggling the memo clears it.
    let (clean_alpha, clean_edited) = (clean(ALPHA), clean(edited));
    let (cold, (cold_h, cold_b)) = delta(ALPHA);
    assert_eq!(cold, clean_alpha, "cold build differs from clean build");
    assert!((3..=6).contains(&cold_h), "cold build computes each unit header once per spelling (path, import), got {cold_h}");
    assert!(cold_b <= 6, "cold build lexes each unit body once per spelling, got {cold_b}");

    let (warm, (warm_h, warm_b)) = delta(ALPHA);
    assert_eq!(warm, cold, "warm build differs");
    assert_eq!((warm_h, warm_b), (0, 0), "unchanged inputs recompute nothing in the front end");

    let (out, (edit_h, edit_b)) = delta(edited);
    assert_eq!(out, clean_edited, "edited build differs from clean build");
    assert_ne!(out, cold, "edit must change the artifact");
    assert!((1..=2).contains(&edit_h), "only the edited unit's header entries are recomputed, got {edit_h}");
    assert!(edit_b <= 2, "only the edited unit's body entries are re-lexed, got {edit_b}");
}

#[test]
fn failures_are_never_memoized_and_keep_their_diagnostic() {
    set_unit_frontend_memo(true);
    let broken = "pub fnc alpha(): int { return true; }\n";
    let first = compile_linked("src/main.atto", &units(broken)).expect_err("broken alpha");
    let second = compile_linked("src/main.atto", &units(broken)).expect_err("broken alpha again");
    assert_eq!((first.code, first.message.clone()), (second.code, second.message.clone()));
    set_unit_frontend_memo(false);
    let clean_err = compile_linked("src/main.atto", &units(broken)).expect_err("clean broken alpha");
    set_unit_frontend_memo(true);
    assert_eq!((first.code, first.message), (clean_err.code, clean_err.message));
}

/// `cargo test --release --test incremental_unit_frontend -- --ignored --nocapture`
/// Edit loop over 32 units (one body edit per iteration), memo on vs off.
#[test]
#[ignore]
fn bench_edit_loop_front_end_reuse() {
    let libs: Vec<(String, String)> = (0..32).map(|u| {
        let mut s = String::new();
        for f in 0..8 { s.push_str(&format!("pub fnc f{u}_{f}(int x): int {{ return x + {f}; }}\n")); }
        (format!("src/m{u}/m{u}.atto"), s)
    }).collect();
    let mut main = String::new();
    for u in 0..32 { main.push_str(&format!("import fnc f{u}_0 from \"./m{u}/m{u}.atto\";\n")); }
    main.push_str("pub fnc main(): int { return ");
    for u in 0..32 { main.push_str(&format!("f{u}_0(1) + ")); }
    main.push_str("0; }\n");
    let run = |memo: bool| {
        set_unit_frontend_memo(memo);
        let start = std::time::Instant::now();
        for i in 0..20 {
            let edited = libs[0].1.replace("return x + 0;", &format!("return x + {};", 1000 + i));
            let mut units = vec![LinkUnit { path: "src/main.atto", package: "app@1.0.0", source: &main }];
            for (k, (p, s)) in libs.iter().enumerate() {
                units.push(LinkUnit { path: p, package: "app@1.0.0", source: if k == 0 { &edited } else { s } });
            }
            compile_linked("src/main.atto", &units).expect("bench build");
        }
        start.elapsed().as_secs_f64() * 1000.0 / 20.0
    };
    // Alternate and keep the best of three so warm-up favors neither side.
    let (mut off, mut on) = (f64::MAX, f64::MAX);
    for _ in 0..3 { off = off.min(run(false)); on = on.min(run(true)); }
    println!("EDIT_LOOP_MS per build: memo_off={off:.2} memo_on={on:.2} speedup={:.2}x", off / on);
    set_unit_frontend_memo(true);
}

#[test]
fn imported_parse_reuse_survives_edit_and_rollback() {
    use atto_compiler::linker::unit_module_misses;
    let edited = "pub fnc alpha(): int { return 42; }\n";
    let baseline = clean(ALPHA);
    let changed = clean(edited);
    let before = unit_module_misses();
    assert_eq!(delta(ALPHA).0, baseline);
    let cold = unit_module_misses();
    assert!(cold >= before + 2);
    assert_eq!(delta(ALPHA).0, baseline);
    assert_eq!(unit_module_misses(), cold);
    assert_eq!(delta(edited).0, changed);
    assert_eq!(unit_module_misses(), cold + 1);
    assert_eq!(delta(ALPHA).0, baseline);
    assert_eq!(unit_module_misses(), cold + 1);
}

#[test]
fn cached_package_export_is_rechecked_for_each_consumer() {
    use atto_compiler::linker::unit_module_misses;
    let ws = include_str!("../stdlib/std/websocket.atto").replacen(
        "define pub module websocket",
        "export pub[pkg] module websocket;\ndefine module websocket",
        1,
    );
    let entry = "tests/stdlib/websocket_quic_compute_smoke.atto";
    let link = |consumer: &str| compile_linked(entry, &[
        LinkUnit { path: entry, package: consumer, source: include_str!("stdlib/websocket_quic_compute_smoke.atto") },
        LinkUnit { path: "stdlib/std/websocket.atto", package: "atto-std@1", source: &ws },
        LinkUnit { path: "stdlib/std/quic.atto", package: "atto-std@1", source: include_str!("../stdlib/std/quic.atto") },
        LinkUnit { path: "stdlib/std/compute.atto", package: "atto-std@1", source: include_str!("../stdlib/std/compute.atto") },
    ]);
    set_unit_frontend_memo(false);
    let denied = link("atto-app@1").unwrap_err();
    assert_eq!(denied.code, "E_VISIBILITY");
    set_unit_frontend_memo(true);
    let allowed = link("atto-std@1").unwrap();
    let before = unit_module_misses();
    let warm = link("atto-app@1").unwrap_err();
    assert_eq!((warm.code, warm.message), (denied.code, denied.message));
    assert_eq!(unit_module_misses(), before);
    assert_eq!(link("atto-std@1").unwrap(), allowed);
}
