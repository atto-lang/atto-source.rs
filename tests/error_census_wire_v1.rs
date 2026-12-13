use atto_compiler::{compile,compile_with_error_path_census,error_census_wire_v1::{IndexContext,compile_with_checked_census_wire},sha256::hex_digest};
#[test]
fn exact_literal_wire_and_unchanged_guest() {
    let compiler="a".repeat(40);let graph="b".repeat(64);
    let ctx=IndexContext{compiler_sha:&compiler,graph_sha256:&graph,generation:7,unit:"src/main.atto",profile:"STRICT"};
    let src="fnc main(): int { return 42; }";
    let (guest,wire)=compile_with_checked_census_wire(src,&ctx).unwrap();
    let (_,census)=compile_with_error_path_census(src).unwrap();
    assert_eq!(guest,compile(src).unwrap());
    let expected=format!("{{\"pin\":{{\"producer\":\"RUST_CHECKED_CENSUS_V1\",\"compiler\":\"{}\",\"source\":\"{}\",\"guest\":\"{}\",\"graph\":\"{}\",\"generation\":\"7\",\"unit\":\"src/main.atto\",\"profile\":\"STRICT\",\"function_index\":{}}},\"nodes\":[{{\"kind\":\"RETURN\",\"targets\":[]}}],\"catches\":[],\"events\":[],\"opaque_regions\":{}}}",compiler,hex_digest(src.as_bytes()),hex_digest(&guest),graph,census.function_index,census.lexical_handlers.opaque_regions);
    assert_eq!(wire,expected);
    assert!(!wire.contains("site_key")&&!wire.contains("occurrence_id")&&!wire.contains("nominal_match"));
}
#[test]
fn rethrow_preserves_lexical_slot_not_occurrence_identity() {
    let compiler="a".repeat(40);let graph="b".repeat(64);
    let ctx=IndexContext{compiler_sha:&compiler,graph_sha256:&graph,generation:0,unit:"main.atto",profile:"COMPATIBILITY"};
    let src=r#"pub fnc main(): int { try { try { throw Error("same"); } catch (Error original) { throw original; } } catch (Error outer) { stdio.println(outer.message); return 42; } }"#;
    let (guest,wire)=compile_with_checked_census_wire(src,&ctx).unwrap();
    assert_eq!(guest,compile(src).unwrap());
    let (_,c)=compile_with_error_path_census(src).unwrap();
    let h=&c.lexical_handlers;
    assert_eq!(h.events.len(),2);
    assert!(wire.contains(&format!("\"catch_candidate\":{},\"operand\":\"CAUGHT_BUILTIN_ERROR\",\"handle_slot\":{}",h.catches[0].ordinal,h.catches[1].snapshot_slot)));
}
#[test]
fn reject_invalid_external_context() {
    let compiler="a".repeat(40);let graph="b".repeat(64);
    for unit in ["../main.atto","/main.atto","a//b","a\"b","a\\b"] {
        let ctx=IndexContext{compiler_sha:&compiler,graph_sha256:&graph,generation:0,unit,profile:"STRICT"};
        assert!(compile_with_checked_census_wire("fnc main(): int { return 42; }",&ctx).is_err());
    }
    let ctx=IndexContext{compiler_sha:&compiler,graph_sha256:&graph,generation:u64::MAX,unit:"main.atto",profile:"STRICT"};
    assert!(compile_with_checked_census_wire("fnc main(): int { return 42; }",&ctx).is_err());
}

#[test]
fn selected_checked_functions_have_independent_ordinals_and_common_guest(){
    use atto_compiler::{compile_with_error_path_censuses,error_census_wire_v1::compile_with_checked_census_wires};
    let source=r#"fnc helper(): int { try { throw Error("bad"); } catch (Error e) { return 7; } }
fnc main(): int { return helper(); }"#;
    let compiler=std::env::var("ATTO_CENSUS_TEST_COMPILER_SHA").unwrap_or_else(|_|"a".repeat(40));let graph="b".repeat(64);
    let ctx=IndexContext{compiler_sha:&compiler,graph_sha256:&graph,generation:7,unit:"src/main.atto",profile:"STRICT"};
    let (guest,main)=compile_with_error_path_census(source).unwrap();
    assert!(main.function_index<2);
    let helper=1-main.function_index;
    let selection=[main.function_index,helper];
    let (batch_guest,censuses)=compile_with_error_path_censuses(source,&selection).unwrap();
    assert_eq!(batch_guest,guest);
    assert_eq!(censuses[0],main);
    assert_eq!(censuses[1].function_name,"helper");
    assert_eq!(censuses[1].function_index,helper);
    assert_eq!(censuses[1].lexical_handlers.events.len(),1);
    assert_eq!(censuses[1].source_sha256,main.source_sha256);
    assert_eq!(censuses[1].guest_sha256,main.guest_sha256);
    let (wire_guest,wires)=compile_with_checked_census_wires(source,&ctx,&selection).unwrap();
    assert_eq!(wire_guest,compile(source).unwrap());
    assert_eq!(wires.len(),2);
    // Optional isolated CI fixture exchange. Only test outputs, never a
    // production path or an authority for expected identity.
    if let Some(dir)=std::env::var_os("ATTO_CENSUS_FIXTURE_DIR"){
        let dir=std::path::PathBuf::from(dir);
        std::fs::write(dir.join("source.atto"),source.as_bytes()).unwrap();
        std::fs::write(dir.join("guest.wasm"),&wire_guest).unwrap();
        for (&index,w) in selection.iter().zip(&wires){
            std::fs::write(dir.join(format!("function-{index}.json")),w.as_bytes()).unwrap();
        }
    }
    assert!(wires[0].contains(&format!("\"function_index\":{}",selection[0])));
    assert!(wires[1].contains(&format!("\"function_index\":{}",selection[1])));
    let (_,reversed)=compile_with_checked_census_wires(source,&ctx,&[helper,selection[0]]).unwrap();
    assert_eq!(reversed,vec![wires[1].clone(),wires[0].clone()]);
    assert!(compile_with_checked_census_wires(source,&ctx,&[]).is_err());
    assert!(compile_with_checked_census_wires(source,&ctx,&[helper,helper]).is_err());
    assert!(compile_with_checked_census_wires(source,&ctx,&[helper,u32::MAX]).is_err());
    assert!(compile_with_checked_census_wires(source,&ctx,&(0..65).collect::<Vec<u32>>()).is_err());
}
