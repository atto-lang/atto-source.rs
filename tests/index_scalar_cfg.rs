use atto_compiler::{compile,compile_with_scalar_cfg};
const CHAIN:&str="fnc increment(int input): int { return input + 1; }\nfnc twice(int input): int { return input + input; }\nfnc main(): int { return twice(increment(10)); }\n";
const BRANCH:&str="fnc main():int{if true{return 42;}else{return 7;}}";
#[test]
fn actual_emission_boundary_and_determinism(){
    for (src,unit) in [(CHAIN,"src/scalar_chain.atto"),(BRANCH,"src/branch.atto")] {
        let (bytes,receipt)=compile_with_scalar_cfg(src,unit).unwrap();
        assert_eq!(bytes,compile(src).unwrap());
        assert_eq!(receipt,compile_with_scalar_cfg(src,unit).unwrap().1);
        assert!(receipt.contains("\"schema\":\"atto-index-scalar-cfg-v1\""));
        assert!(receipt.contains(&atto_compiler::sha256::hex_digest(src.as_bytes())));
        assert!(receipt.contains(if src==CHAIN{"\"op\":\"Call\""}else{"\"op\":\"branch\""}));
    }
}
#[test]
fn rejects_unsupported_or_invalid_without_receipt(){
    for src in ["fnc main():int{return true;}","fnc main():int{return missing;}",
                "fnc main():int{loop { break; } return 42;}",
                "fnc main():int{stdio.println(42);return 0;}",
                "import square from \"./math.atto\"; fnc main():int{return square(7);}"]{
        assert!(compile_with_scalar_cfg(src,"src/main.atto").is_err(),"{src}");
    }
    for unit in ["","../main.atto","a//b","a\\b","/main.atto","a:b"]{
        assert!(compile_with_scalar_cfg(CHAIN,unit).is_err(),"{unit}");
    }
}

#[test]
fn loop_receipt_carries_initialized_slots_and_preserves_guest_bytes(){
    for src in [
        "fnc main(): int { let int i = 0; while i != 10 { set i <- i + 1; } return i; }",
        "fnc main(): int { let int i = 3; let int a = 7; let int b = 9; while i != 0 { const int old = a; set a <- b; set b <- old; set i <- i - 1; } return a; }",
        "fnc main(): int { let int i = 0; while i != 0 { set i <- i + 1; } return i; }"
    ]{
        let (bytes,receipt)=compile_with_scalar_cfg(src,"src/loop.atto").unwrap();
        assert_eq!(bytes,compile(src).unwrap());
        assert_eq!(receipt,compile_with_scalar_cfg(src,"src/loop.atto").unwrap().1);
        assert!(receipt.contains("\"op\":\"jump\""));
        assert!(receipt.contains("\"params\":[{\"id\":"));
    }
}

#[test]
fn canonical_unit_shared_between_cli_facts_and_checked_cfg() {
    use atto_compiler::valid_index_unit;
    let root=std::env::temp_dir().join(format!("atto-shared-unit-{}",std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
    let root=Temp(root);
    let source=root.0.join("case.atto");let facts=root.0.join("facts.jsonl");
    std::fs::write(&source,CHAIN).unwrap();
    let baseline=compile(CHAIN).unwrap();
    for unit in ["logical".to_owned(),"main.ores".to_owned(),"src/日本😀".to_owned(),
        "src/é".to_owned(),"src/e\u{301}".to_owned(),"x".repeat(4096),"é".repeat(600)] {
        assert!(valid_index_unit(&unit));
        let (bytes,cfg)=compile_with_scalar_cfg(CHAIN,&unit).unwrap();
        assert_eq!(bytes,baseline);
        let result=std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
          .args(["--check",source.to_str().unwrap(),"--index",facts.to_str().unwrap(),"--index-unit",&unit]).output().unwrap();
        assert!(result.status.success(),"{:?}",result.stderr);
        let header=std::fs::read_to_string(&facts).unwrap();
        let field=format!("\"unit\":\"{unit}\"");
        assert!(header.lines().next().unwrap().contains(&field));
        assert!(cfg.contains(&field));
    }
    for unit in ["","/a","a/","a//b","a/./b","a/../b","a:b","a\\b","a\u{85}b"] {
        assert!(!valid_index_unit(unit));
        assert!(compile_with_scalar_cfg(CHAIN,unit).is_err());
        std::fs::remove_file(&facts).ok();
        let result=std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
          .args(["--check",source.to_str().unwrap(),"--index",facts.to_str().unwrap(),"--index-unit",unit]).output().unwrap();
        assert_eq!(result.status.code(),Some(2));assert!(!facts.exists());
    }
    assert!(compile_with_scalar_cfg(CHAIN,&"x".repeat(1048576)).is_err());
    // Independent Unicode category/range oracle for every representable scalar.
    let mut count=0;
    for cp in 0..=0x10ffff { if let Some(c)=char::from_u32(cp) {
        let unit=format!("a{c}b");
        let expected=!(cp<=31||(127..=159).contains(&cp)||cp==58||cp==92);
        assert_eq!(valid_index_unit(&unit),expected,"U+{cp:04X}");count+=1;
    }}
    assert_eq!(count,1_112_064);
    println!("RUST_SHARED_INDEX_UNIT_PASS unicode_scalars={count} actual_positive=7 actual_negative=9");
}

#[test]
fn terminal_conditional_expression_keeps_lazy_branch_boundaries() {
    for flag in ["true","false"] {
        let src=format!("fnc pick(bool enabled,int a,int b): int {{ return if enabled then a else b fi; }}\nfnc main(): int {{ return pick({flag},42,7); }}\n");
        let (bytes,cfg)=compile_with_scalar_cfg(&src,"src/branch.atto").unwrap();
        assert_eq!(bytes,compile(&src).unwrap());
        assert_eq!(cfg,compile_with_scalar_cfg(&src,"src/branch.atto").unwrap().1);
        assert_eq!(cfg.matches(r#""op":"branch""#).count(),1);
        assert_eq!(cfg.matches(r#""op":"return""#).count(),3);
    }
    // The unselected arm must remain a separate block, not an eagerly
    // evaluated select operand. Ordinary guest emission is authoritative.
    let src="fnc pick(bool enabled,int a,int b): int { return if enabled then a else a + b fi; } fnc main(): int { return pick(true,42,7); }";
    let (bytes,cfg)=compile_with_scalar_cfg(src,"src/lazy.atto").unwrap();
    assert_eq!(bytes,compile(src).unwrap());
    assert!(cfg.contains(r#""op":"CheckedAdd""#));
    assert_eq!(cfg.matches(r#""op":"branch""#).count(),1);
    // The ordinary compiler checks an unproven division while it runs. The
    // index has no record for that, so it must refuse instead of leaving it out.
    let denied="fnc pick(bool enabled,int a,int b): int { return if enabled then a else Integer.div_trunc(a, b) fi; } fnc main(): int { return pick(true,42,0); }";
    assert!(compile(denied).is_ok());
    assert!(compile_with_scalar_cfg(denied,"src/denied.atto").is_err());
    for src in [
        "fnc main():int { return if true then 42 else missing fi; }",
        "fnc main():int { return if 1 then 42 else 7 fi; }",
        "fnc main():int { return if true then 42 else false fi; }",
    ] { assert!(compile_with_scalar_cfg(src,"src/invalid.atto").is_err(),"{src}"); }
}

#[test]
fn scalar_cfg_receipt_budget_is_not_logical_identity() {
    const LIMIT: usize = 1_048_576;
    let baseline = compile(CHAIN).unwrap();
    let (_, small) = compile_with_scalar_cfg(CHAIN, "x").unwrap();
    let fixed = small.len() - 1;
    assert!(fixed > 0 && fixed < LIMIT);
    let payload = LIMIT - fixed;
    let ascii = "x".repeat(payload);
    let escaped = "\"".repeat(payload / 2) + &"x".repeat(payload % 2);
    for unit in [ascii, escaped] {
        assert!(atto_compiler::valid_index_unit(&unit));
        let (guest, receipt) = compile_with_scalar_cfg(CHAIN, &unit).unwrap();
        assert_eq!(guest, baseline);
        assert_eq!(receipt.len(), LIMIT);
        assert_eq!(receipt, compile_with_scalar_cfg(CHAIN, &unit).unwrap().1);
        assert!(compile_with_scalar_cfg(CHAIN, &(unit + "x")).is_err());
    }
    for unit in ["x".repeat(LIMIT + 1), "é".repeat(LIMIT / 2 + 1),
                 "\"".repeat(LIMIT / 2)] {
        assert!(atto_compiler::valid_index_unit(&unit));
        assert!(compile_with_scalar_cfg(CHAIN, &unit).is_err());
    }
    println!("RUST_CFG_RECEIPT_BUDGET_PASS exact=2 one_over=2 preflight=3 guest_invariance=2");
}
