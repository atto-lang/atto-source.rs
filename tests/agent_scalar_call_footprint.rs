use atto_compiler::{compile_with_scalar_call_footprint as footprint,compile_with_scalar_cfg,sha256::hex_digest};
#[test]
fn resolved_calls_and_transitive_hazards_are_compiler_owned(){
    let source="fnc leaf(int x):int{return x+1;} fnc middle(int x):int{return leaf(x);} fnc other(int x):int{return x;} fnc main():int{return middle(41);}";
    let (guest,report)=footprint(source,"main.atto",&"a".repeat(40)).unwrap();
    let (old,cfg)=compile_with_scalar_cfg(source,"main.atto").unwrap();
    assert_eq!(guest,old);
    assert!(report.contains(&format!("\"cfg_sha256\":\"{}\"",hex_digest(cfg.as_bytes()))));
    assert!(report.contains("\"target\":\"middle\""));
    assert!(report.contains("\"reachable_callables\":[\"leaf\",\"middle\"]"));
    assert!(report.contains("\"checked_arithmetic_sites\":0,\"loop_sites\":0,\"transitive_checked_arithmetic\":true"));
    assert!(report.contains("\"destination\":\"main\""));
    assert_eq!(report,footprint(source,"main.atto",&"a".repeat(40)).unwrap().1);
    let changed=source.replace("middle(41)","other(42)");
    let (_,new)=footprint(&changed,"main.atto",&"a".repeat(40)).unwrap();
    assert!(new.contains("\"target\":\"other\""));
    assert!(new.contains("\"reachable_callables\":[\"other\"],\"checked_arithmetic_sites\":0,\"loop_sites\":0,\"transitive_checked_arithmetic\":false"));
}
#[test]
fn loops_and_unsupported_programs_are_distinguished(){
    let s="fnc main():int{let int i=0;while i != 2 {set i <- i+1;}return i;}";
    let (_,r)=footprint(s,"main.atto",&"a".repeat(40)).unwrap();
    assert!(r.contains("\"loop_sites\":1,\"transitive_checked_arithmetic\":true,\"transitive_loop\":true"));
    for s in ["fnc main():int{return true;}","fnc main():int{stdio.println(42);return 0;}"]{
        assert!(footprint(s,"main.atto",&"a".repeat(40)).is_err());
    }
}
