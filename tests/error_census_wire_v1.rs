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
