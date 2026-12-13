use atto_compiler::{compile,error_census_wire_v1::{IndexContext,compile_with_direct_census_identities},incremental_declaration_id::DeclId};
fn ctx<'a>(a:&'a str,b:&'a str)->IndexContext<'a>{IndexContext{compiler_sha:a,graph_sha256:b,generation:7,unit:"src/main.atto",profile:"STRICT"}}
#[test]
fn actual_direct_declaration_order_and_guest(){
    let a="a".repeat(40);let b="b".repeat(64);let c=ctx(&a,&b);
    let src="fnc helper(): int { try { throw Error(\"bad\"); } catch (Error e) { return 7; } }\nfnc main(): int { return helper(); }";
    let (guest,rows)=compile_with_direct_census_identities(src,&c,"workspace:demo",&[1,0]).unwrap();
    assert_eq!(guest,compile(src).unwrap());assert_eq!(rows.len(),2);
    for (row,index,name,line) in [(&rows[0],1,"main",2),(&rows[1],0,"helper",1)]{
        assert_eq!(row.function_index,index);assert_eq!(row.declaration_line,line);
        let want=DeclId{package_instance:"workspace:demo",scope_kind:"file",scope:c.unit,enclosing:&[],kind:"function",name,overload:&[]}.canonical().unwrap();
        assert_eq!(row.canonical_declaration,want);
        assert!(row.wire.contains(&format!("\"function_index\":{index}")));
    }
    assert_ne!(rows[0].canonical_declaration,rows[1].canonical_declaration);
    let (_,other)=compile_with_direct_census_identities(src,&c,"workspace:other",&[1]).unwrap();
    assert_ne!(rows[0].canonical_declaration,other[0].canonical_declaration);
    assert_eq!(rows[0].wire,other[0].wire);
}
#[test]
fn unsupported_or_ambiguous_profile_is_atomic(){
    let a="a".repeat(40);let b="b".repeat(64);let c=ctx(&a,&b);
    let src="fnc main(): int { return 42; }";
    for indices in [&[][..],&[0,0],&[0,1]]{assert!(compile_with_direct_census_identities(src,&c,"workspace:demo",indices).is_err());}
    assert!(compile_with_direct_census_identities(src,&c,"",&[0]).is_err());
    let overloaded="fnc helper(x: int): int { return x; } fnc helper(): int { return 7; } fnc main(): int { return helper(); }";
    assert!(compile(overloaded).is_ok());assert!(compile_with_direct_census_identities(overloaded,&c,"workspace:demo",&[0]).is_err());
}
