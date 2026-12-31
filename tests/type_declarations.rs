#![allow(clippy::format_collect, clippy::needless_range_loop)] // test-table construction
//! Rust regression matrix for proposed AttoLang type headers.
//! Syntax preflight is deliberately distinct from executable Wasm emission.
use atto_compiler::type_declarations::{
    contains_type_declaration, parse_source, TypeDeclarationKind, TypeExpression,
};
use atto_compiler::lexer::lex;

fn accepts(src: &str) {
    parse_source(src).unwrap_or_else(|d| panic!("{src:?}: {}", d.render()));
}
fn rejects(src: &str, code: &str) {
    let d = match parse_source(src) {
        Ok(_) => panic!("unexpectedly accepted: {src}"),
        Err(d) => d,
    };
    assert_eq!(d.code, code, "for {src}: {}", d.render());
}

#[test]
fn proposed_examples_are_accepted_by_type_preflight() {
    accepts("define type Foo as bool | int");
    accepts("declare type Foo = bool | int");
    accepts("define type Bar as interface Z {}");
    accepts("define type Bar as trait Z {}");
    accepts("declare type Star = Z;");
}

#[test]
fn declaration_and_definition_can_match_regardless_of_union_order() {
    let v = parse_source("declare type Foo = bool | int; define type Foo as int | bool").unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].kind, TypeDeclarationKind::Declare);
    assert_eq!(v[1].kind, TypeDeclarationKind::Define);
    assert_eq!(v[1].expression,
        TypeExpression::Union(vec!["int".into(), "bool".into()]));
}

#[test]
fn inline_nominal_identity_is_shared_with_the_alias() {
    accepts("declare type Bar = Z; define type Bar as interface Z {}");
    accepts("declare type Other = T; define type Other as trait T {}");
    accepts("define type Bar as interface Z {} declare type Star = Z;");
    accepts("define type Bar as interface Z {};");
}

#[test]
fn final_semicolon_optional_only_at_end_of_file_for_bare_expressions() {
    accepts("define type One as bool");
    accepts("define type One as bool; declare type Two = One");
    rejects("define type One as bool declare type Two = One", "E_SYNTAX");
    rejects("declare type One = int define type Two as bool", "E_SYNTAX");
}

#[test]
fn separator_confusion_is_rejected() {
    rejects("define type Foo = bool | int;", "E_SYNTAX");
    rejects("declare type Foo as bool;", "E_SYNTAX");
    rejects("define type Foo bool;", "E_SYNTAX");
    rejects("declare type Foo bool;", "E_SYNTAX");
}

#[test]
fn trailing_or_missing_union_arms_are_rejected() {
    rejects("define type Foo as bool |", "E_SYNTAX");
    rejects("define type Foo as | bool", "E_SYNTAX");
    rejects("define type Foo as bool || int", "E_SYNTAX");
}

#[test]
fn duplicate_arms_declarations_and_definitions_are_rejected() {
    rejects("define type Foo as bool | bool;", "E_DUPLICATE");
    rejects("declare type Foo = bool; declare type Foo = bool;", "E_DUPLICATE");
    rejects("define type Foo as int; define type Foo as int;", "E_DUPLICATE");
    rejects("define type A as interface Z {} define type B as interface Z {}", "E_DUPLICATE");
}

#[test]
fn signatures_must_match_definitions() {
    rejects("declare type Foo = bool; define type Foo as int;", "E_SIGNATURE");
    rejects("define type Foo as bool | int; declare type Foo = int | string", "E_SIGNATURE");
}

#[test]
fn aliases_must_not_create_recursion_without_nominal_anchor() {
    rejects("define type A as A", "E_TYPE_CYCLE");
    rejects("declare type A = B; define type B as A", "E_TYPE_CYCLE");
    rejects("define type A as A | int", "E_TYPE_CYCLE");
    rejects("define type A as B | int; define type B as A", "E_TYPE_CYCLE");
    accepts("declare type Star = ExternalZ;");
}

#[test]
fn builtin_names_are_not_redefined() {
    rejects("define type bool as int", "E_SYNTAX");
    rejects("declare type int = bool", "E_SYNTAX");
    rejects("define type interface as bool", "E_SYNTAX");
}

#[test]
fn unsupported_member_bodies_and_nominal_unions_fail_closed() {
    rejects("define type Bar as interface Z { fnc test(): void; }", "E_UNSUPPORTED");
    rejects("define type Bar as trait T { fnc ping() {} }", "E_UNSUPPORTED");
    rejects("define type Foo as interface Z {} | int", "E_UNSUPPORTED");
    rejects("declare type Foo = interface Z {}", "E_SYNTAX");
}

#[test]
fn detector_ignores_nested_fake_type_declarations() {
    let source = "fnc main(): int { return 4; /* define type Fake as bool */ }";
    assert!(!contains_type_declaration(&lex(source).unwrap()));
    assert!(contains_type_declaration(&lex("define type Real as bool").unwrap()));
}

#[test]
fn parsing_is_not_codegen_success() {
    let source = "define type Foo as bool | int";
    assert!(parse_source(source).is_ok());
    let err = atto_compiler::compile(source).unwrap_err();
    assert_eq!(err.code, "E_UNSUPPORTED");
}

#[test]
fn a_negative_type_contract_cannot_emit_wasm() {
    for src in ["define type Foo = bool", "define type Foo as bool |",
                "declare type Foo as bool"] {
        assert!(atto_compiler::compile(src).is_err(), "{src}");
    }
}


#[test]
fn structural_declaration_shapes_are_transparent_and_deterministic() {
    let v = parse_source("define record A { int x; bool y; } define record B { bool y; int x; }").unwrap();
    assert_eq!(v[0].expression, v[1].expression);
    assert_eq!(v[0].expression, TypeExpression::Record(vec![("x".into(),"int".into()),("y".into(),"bool".into())]));
    let v = parse_source("define tuple A (int, bool); define tuple B (bool, int); define tuple C (); define tuple D (int,);").unwrap();
    assert_ne!(v[0].expression, v[1].expression);
    assert_eq!(v[2].expression, TypeExpression::Tuple(vec![]));
    assert_eq!(v[3].expression, TypeExpression::Tuple(vec!["int".into()]));
    let v = parse_source("declare type Headers = Map<string,string>; define map Headers <string,string>; define type Alias as Map<string,string>;").unwrap();
    assert_eq!(v[0].expression, v[1].expression);
    assert_eq!(v[1].expression, v[2].expression);
}

#[test]
fn structural_alias_rejects_malformed_and_recursive_types() {
    for s in [
        "define record Bad { int x; bool x; }",
        "define map A <int,int>; define tuple A (int);",
    ] { rejects(s,"E_DUPLICATE"); }
    for s in [
        "define record Bad { int x }",
        "define tuple Bad (int,,bool);",
        "define map Bad <int>;",
        "define map Bad <int,bool,int>;",
        "define map Map <int,bool>;",
        "define map Bad <Map<int,int>,bool>;",
        "declare record R { int x; }",
        "define type A = Map<int,int>;",
        "define record R { int f64; }",
    ] { rejects(s,"E_SYNTAX"); }
    for s in [
        "define record R { R x; }",
        "define tuple A (B); define map B <int,A>;",
        "define map A <int,A>;",
    ] { rejects(s,"E_TYPE_CYCLE"); }
    rejects("declare type A = Map<int,bool>; define map A <bool,int>;","E_SIGNATURE");
    // Field names must be ordinary identifiers: `f64` is a builtin type name and
    // would be rejected by name resolution before the 128-field limit is reached.
    let fields=(0..129).map(|i|format!("int x{i};")).collect::<Vec<_>>().join("");
    rejects(&format!("define record R {{ {fields} }}"),"E_SOURCE_LIMIT");
    let items=vec!["int";129].join(",");
    rejects(&format!("define tuple R ({items});"),"E_SOURCE_LIMIT");
}

#[test]
fn structural_header_detection_is_contextual_and_cannot_emit_wasm() {
    for s in [
        "define record R { int x; }",
        "define tuple T (int,bool);",
        "define map M <int,bool>;",
    ] {
        assert!(contains_type_declaration(&lex(s).unwrap()));
        accepts(s);
        assert_eq!(atto_compiler::compile(s).unwrap_err().code,"E_UNSUPPORTED");
    }
    for s in [
        "fnc main(): int { /* define record X {} */ return 42; }",
        "fnc main(): int { let map = 42; return map; }",
        "fnc main(): int { stdio.println(\"define tuple Fake ()\"); return 42; }",
    ] { assert!(!contains_type_declaration(&lex(s).unwrap())); }
    assert!(atto_compiler::compile("define record R { int x; } pub fnc main(): int { return 42; }").is_err());
}

#[test]
fn closed_alias_resolution_interns_shapes_without_erasing_nominal_identity() {
    use atto_compiler::type_declarations::{resolve_closed_source, ResolvedShape};
    let r = resolve_closed_source(concat!(
        "define type A as int; define type B as A;",
        "define record R { A x; bool y; } define record S { bool y; B x; }",
        "define tuple T (R,S); define tuple U (S,R);",
        "define tuple V (int,bool); define tuple W (bool,int);",
        "define map M <A,R>; define type N as Map<int,S>;",
        "define map O <R,A>;",
        "define type I as interface First {} define type J as interface Second {}",
        "define record NI { I x; } define record NJ { J x; }",
    )).unwrap();
    let id = |name: &str| r.symbols[name];
    assert_eq!(id("A"), id("B"));
    assert_eq!(id("R"), id("S"));
    assert_eq!(id("T"), id("U"));
    assert_ne!(id("V"), id("W"));
    assert_eq!(id("M"), id("N"));
    assert_ne!(id("M"), id("O"));
    assert_eq!(id("I"), id("First"));
    assert_ne!(id("I"), id("J"));
    assert_ne!(id("NI"), id("NJ"));
    assert_eq!(r.nodes[id("T")], ResolvedShape::Tuple(vec![id("R"),id("R")]));
}

#[test]
fn closed_resolution_is_bounded_and_rejects_unknown_types() {
    use atto_compiler::type_declarations::resolve_closed_source;
    let mut src = String::from("define type A0 as int;");
    for i in 1..=20 {
        src.push_str(&format!("define tuple A{i} (A{},A{});",i-1,i-1));
    }
    let r = resolve_closed_source(&src).unwrap();
    assert_eq!(r.nodes.len(), 24); // four scalars and twenty shared DAG nodes
    assert!(resolve_closed_source("define tuple T (Unknown,int);").is_err());
    assert!(resolve_closed_source("define map A <int,A>;").is_err());
    assert!(resolve_closed_source("define type A as int | bool;").is_err());
    assert!(resolve_closed_source("define type Map as int;").is_err());
    assert!(parse_source("define tuple T (Unknown,int);").is_ok()); // old preflight only
}

#[test]
fn malformed_token_stream_rejected_instead_of_stalling_or_hiding_input() {
    use atto_compiler::type_declarations::parse_tokens;
    let mut toks = lex("define type A as int;").unwrap();
    let eof = toks.pop().unwrap();
    assert_eq!(parse_tokens(&toks).unwrap_err().code,"E_EOF");
    toks.insert(1,eof.clone());
    toks.push(eof);
    assert_eq!(parse_tokens(&toks).unwrap_err().code,"E_EOF");
}

#[test]
fn leading_legacy_record_keeps_existing_executable_pipeline() {
    let legacy = r#"
        define record Receipt as int id; string status; end
        pub fnc main(): int {
            val receipt = Receipt{status:"ok",id:42};
            return receipt.id;
        }
    "#;
    assert!(!contains_type_declaration(&lex(legacy).unwrap()));
    let wasm = atto_compiler::compile(legacy).unwrap_or_else(|e| panic!("legacy Record regression: {}", e.render()));
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
    let proposed = "define record Receipt { int id; string status; }";
    assert!(contains_type_declaration(&lex(proposed).unwrap()));
    assert_eq!(atto_compiler::compile(proposed).unwrap_err().code, "E_UNSUPPORTED");
}

#[test]
fn scalar_leaf_budget_counts_occurrences_not_unique_shape_ids() {
    use atto_compiler::type_declarations::resolve_closed_source;
    let mut src = String::from("define type A0 as int;");
    for i in 1..=20 {
        src.push_str(&format!("define tuple A{i} (A{},A{});", i-1, i-1));
    }
    src.push_str("define tuple Empty (); define record Named { A2 x; bool y; } define map M <int,bool>;");
    let r = resolve_closed_source(&src).unwrap();
    assert_eq!(r.scalar_leaf_count(r.symbols["A20"], 1 << 20).unwrap(), 1 << 20);
    assert_eq!(r.scalar_leaf_count(r.symbols["A20"], (1 << 20) - 1).unwrap_err().code, "E_SOURCE_LIMIT");
    assert_eq!(r.scalar_leaf_count(r.symbols["Named"], 5).unwrap(), 5);
    assert_eq!(r.scalar_leaf_count(r.symbols["Empty"], 0).unwrap(), 0);
    assert_eq!(r.scalar_leaf_count(r.symbols["M"], u64::MAX).unwrap_err().code, "E_UNSUPPORTED");
    assert_eq!(r.scalar_leaf_count(r.symbols["string"], u64::MAX).unwrap_err().code, "E_UNSUPPORTED");
}

#[test]
fn scalar_leaf_budget_rejects_overflow_and_forged_graph_edges() {
    use atto_compiler::type_declarations::{ClosedShapes, ResolvedShape};
    let mut r = ClosedShapes { symbols: Default::default(), nodes: vec![ResolvedShape::Scalar("int".into())] };
    for i in 0..64 { r.nodes.push(ResolvedShape::Tuple(vec![i,i])); }
    assert_eq!(r.scalar_leaf_count(63,u64::MAX).unwrap(),1u64 << 63);
    assert_eq!(r.scalar_leaf_count(64,u64::MAX).unwrap_err().code,"E_SOURCE_LIMIT");
    r.nodes.push(ResolvedShape::Tuple(vec![65])); // self edge
    assert_eq!(r.scalar_leaf_count(65,u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
    assert_eq!(r.scalar_leaf_count(66,u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn candidate_scalar_layout_is_canonical_aligned_and_bounded() {
    use atto_compiler::type_declarations::{resolve_closed_source, CandidateScalarLayout};
    let r = resolve_closed_source(concat!(
        "define record R { bool a; int b; bool c; }",
        "define record S { bool c; int b; bool a; }",
        "define tuple T (bool,int,bool); define tuple U (int,bool,bool);",
        "define tuple Nested (R,R); define tuple Empty ();",
        "define tuple WithEmpty (Empty,bool,Empty); define map M <int,bool>;",
    )).unwrap();
    let plan = |name: &str, cap| r.candidate_scalar_layout(r.symbols[name],cap);
    let want = CandidateScalarLayout { bytes:24, alignment:8, offsets:vec![0,8,16] };
    assert_eq!(plan("R",24).unwrap(),want);
    assert_eq!(plan("S",24).unwrap(),want);
    assert_eq!(plan("T",24).unwrap(),want);
    assert_eq!(plan("U",16).unwrap(),CandidateScalarLayout {bytes:16,alignment:8,offsets:vec![0,8,9]});
    assert_eq!(plan("Nested",48).unwrap(),CandidateScalarLayout {bytes:48,alignment:8,offsets:vec![0,24]});
    assert_eq!(plan("Empty",0).unwrap(),CandidateScalarLayout {bytes:0,alignment:1,offsets:vec![]});
    assert_eq!(plan("WithEmpty",1).unwrap(),CandidateScalarLayout {bytes:1,alignment:1,offsets:vec![0,0,1]});
    assert_eq!(plan("R",23).unwrap_err().code,"E_LAYOUT_OVERFLOW");
    assert_eq!(plan("M",u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
    assert_eq!(plan("string",u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn candidate_layout_rejects_overflow_and_forged_shapes() {
    use atto_compiler::type_declarations::{ClosedShapes, ResolvedShape};
    let mut r = ClosedShapes {symbols:Default::default(),nodes:vec![ResolvedShape::Scalar("int".into())]};
    for i in 0..61 { r.nodes.push(ResolvedShape::Tuple(vec![i,i])); }
    assert_eq!(r.candidate_scalar_layout(60,u64::MAX).unwrap().bytes,1u64<<63);
    assert_eq!(r.candidate_scalar_layout(61,u64::MAX).unwrap_err().code,"E_LAYOUT_OVERFLOW");
    r.nodes.push(ResolvedShape::Tuple(vec![62]));
    assert_eq!(r.candidate_scalar_layout(62,u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
    r.nodes.push(ResolvedShape::Record(vec![("b".into(),0),("a".into(),0)]));
    assert_eq!(r.candidate_scalar_layout(63,u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
    r.nodes.push(ResolvedShape::Tuple(vec![0;129]));
    assert_eq!(r.candidate_scalar_layout(64,u64::MAX).unwrap_err().code,"E_SOURCE_LIMIT");
    assert_eq!(r.candidate_scalar_layout(65,u64::MAX).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn candidate_projection_preserves_occurrence_offsets_and_checks_path_kinds() {
    use atto_compiler::type_declarations::{resolve_closed_source, ShapeProjection::*};
    let r=resolve_closed_source(concat!(
        "define record R { bool a; int b; }",
        "define tuple Empty (); define tuple PairOfR (R,R,Empty);"
    )).unwrap();
    let root=r.symbols["PairOfR"];
    let left=r.candidate_project(root,&[Element(0),Field("b")],32).unwrap();
    let right=r.candidate_project(root,&[Element(1),Field("b")],32).unwrap();
    assert_eq!((left.shape,left.offset,left.bytes,left.alignment),(r.symbols["int"],8,8,8));
    assert_eq!((right.shape,right.offset,right.bytes,right.alignment),(left.shape,24,8,8));
    let empty=r.candidate_project(root,&[Element(2)],32).unwrap();
    assert_eq!((empty.offset,empty.bytes,empty.alignment),(32,0,1));
    assert_eq!(r.candidate_project(root,&[],32).unwrap().bytes,32);
    assert_eq!(r.candidate_project(root,&[Element(3)],32).unwrap_err().code,"E_NO_FIELD");
    assert_eq!(r.candidate_project(root,&[Element(0),Field("missing")],32).unwrap_err().code,"E_NO_FIELD");
    assert_eq!(r.candidate_project(root,&[Field("a")],32).unwrap_err().code,"E_UNSUPPORTED");
    assert_eq!(r.candidate_project(root,&[Element(0),Element(0)],32).unwrap_err().code,"E_UNSUPPORTED");
    assert_eq!(r.candidate_project(root,&[Element(0)],31).unwrap_err().code,"E_LAYOUT_OVERFLOW");
    assert_eq!(r.candidate_project(root,&[Element(0);129],32).unwrap_err().code,"E_SOURCE_LIMIT");
}

#[test]
fn rust_candidate_layout_differential_against_independent_scan_oracle() {
    use atto_compiler::type_declarations::{ClosedShapes,ResolvedShape,CandidateScalarLayout,ShapeProjection};
    let dims=[(1u64,1u64),(8,8),(0,1)];
    let mut cases=0;
    let mut projections=0;
    for len in 0..=4usize {
        for code in 0..3usize.pow(len as u32) {
            let mut num=code;
            let mut ids=Vec::new();
            for _ in 0..len { ids.push(num%3);num/=3; }
            let graph=ClosedShapes {symbols:Default::default(),nodes:vec![
                ResolvedShape::Scalar("bool".into()),ResolvedShape::Scalar("int".into()),
                ResolvedShape::Tuple(vec![]),ResolvedShape::Tuple(ids.clone())
            ]};
            for cap in 0..=40u64 {
                let oracle=(|| {
                    let mut cursor=0;let mut offsets=Vec::new();let mut alignment=1;
                    for &id in &ids {
                        let (bytes,a)=dims[id];alignment=alignment.max(a);
                        let start=(cursor..=cap).find(|p| p%a==0)?;
                        cursor=start+bytes;
                        if cursor>cap{return None;}
                        offsets.push(start);
                    }
                    let bytes=(cursor..=cap).find(|p|p%alignment==0)?;
                    Some(CandidateScalarLayout{bytes,alignment,offsets})
                })();
                match oracle {
                    Some(want)=>{
                        assert_eq!(graph.candidate_scalar_layout(3,cap).unwrap(),want);
                        for (slot,&id) in ids.iter().enumerate() {
                            let got=graph.candidate_project(3,&[ShapeProjection::Element(slot)],cap).unwrap();
                            assert_eq!((got.shape,got.offset,got.bytes,got.alignment),
                                (id,want.offsets[slot],dims[id].0,dims[id].1));
                            projections+=1;
                        }
                    }
                    None=>assert_eq!(graph.candidate_scalar_layout(3,cap).unwrap_err().code,"E_LAYOUT_OVERFLOW"),
                }
                cases+=1;
            }
        }
    }
    assert_eq!(cases,4961);
    assert!(projections>0);
    println!("RUST_LAYOUT_DIFFERENTIAL cases={cases} projections={projections}");
}

#[test]
fn candidate_slots_preserve_occurrences_and_padding() {
    use atto_compiler::type_declarations::{resolve_closed_source,CandidateScalarKind::*,CandidateScalarSlot};
    let r=resolve_closed_source(concat!(
        "define record R { bool a; int b; }",
        "define tuple Empty (); define tuple P (R,Empty,R,float);"
    )).unwrap();
    let id=r.symbols["P"];
    let expected=vec![
        CandidateScalarSlot{kind:Bool,offset:0,bytes:1},
        CandidateScalarSlot{kind:Int,offset:8,bytes:8},
        CandidateScalarSlot{kind:Bool,offset:16,bytes:1},
        CandidateScalarSlot{kind:Int,offset:24,bytes:8},
        CandidateScalarSlot{kind:Float,offset:32,bytes:8},
    ];
    assert_eq!(r.candidate_scalar_slots(id,40,5,8).unwrap(),expected);
    assert_eq!(r.candidate_scalar_slots(id,40,4,8).unwrap_err().code,"E_SOURCE_LIMIT");
    assert_eq!(r.candidate_scalar_slots(id,40,5,7).unwrap_err().code,"E_SOURCE_LIMIT");
    assert_eq!(r.candidate_scalar_slots(id,39,5,8).unwrap_err().code,"E_LAYOUT_OVERFLOW");
    assert!(r.candidate_scalar_slots(id,40,5,65_537).is_err());
}

#[test]
fn candidate_slots_skip_exponentially_repeated_empty_subgraphs() {
    use atto_compiler::type_declarations::{ClosedShapes,ResolvedShape,CandidateScalarKind,CandidateScalarSlot};
    let mut r=ClosedShapes{symbols:Default::default(),nodes:vec![ResolvedShape::Tuple(vec![])]};
    for i in 0..50 {r.nodes.push(ResolvedShape::Tuple(vec![i,i]));}
    assert!(r.candidate_scalar_slots(50,0,0,0).unwrap().is_empty());
    r.nodes.push(ResolvedShape::Scalar("bool".into()));
    r.nodes.push(ResolvedShape::Tuple(vec![50,51,50]));
    assert_eq!(r.candidate_scalar_slots(52,1,1,2).unwrap(),
        vec![CandidateScalarSlot{kind:CandidateScalarKind::Bool,offset:0,bytes:1}]);
    assert_eq!(r.candidate_scalar_slots(52,1,1,1).unwrap_err().code,"E_SOURCE_LIMIT");
}

#[test]
fn candidate_slots_agree_with_independent_nested_projection_walk() {
    use atto_compiler::type_declarations::{ClosedShapes,ResolvedShape,CandidateScalarKind,CandidateScalarSlot,ShapeProjection};
    let mut cases=0;
    for a in 0..3usize {for b in 0..3usize {for c in 0..3usize {
        let r=ClosedShapes{symbols:Default::default(),nodes:vec![
            ResolvedShape::Scalar("bool".into()),ResolvedShape::Scalar("int".into()),ResolvedShape::Tuple(vec![]),
            ResolvedShape::Tuple(vec![a,b]),ResolvedShape::Tuple(vec![3,c,3]),
        ]};
        let mut want=Vec::new();
        for outer in 0..3 {
            let paths:Vec<Vec<ShapeProjection<'_>>>=if outer==1 {
                vec![vec![ShapeProjection::Element(outer)]]
            } else {
                (0..2).map(|inner|vec![ShapeProjection::Element(outer),ShapeProjection::Element(inner)]).collect()
            };
            for path in paths {
                let p=r.candidate_project(4,&path,128).unwrap();
                if p.bytes==0 {continue;}
                let kind=if p.shape==0 {CandidateScalarKind::Bool} else {CandidateScalarKind::Int};
                want.push(CandidateScalarSlot{kind,offset:p.offset,bytes:p.bytes});
            }
        }
        assert_eq!(r.candidate_scalar_slots(4,128,5,8).unwrap(),want);
        cases+=1;
    }}}
    assert_eq!(cases,27);
}

#[test]
fn scalar_construction_checks_types_initialization_and_source_order() {
    use atto_compiler::type_declarations::{
        resolve_closed_source,CandidateScalarKind::*,CandidateScalarOp::*,CandidateScalarInstruction
    };
    let r=resolve_closed_source("define record R { bool a; int z; } define tuple Empty ();").unwrap();
    let root=r.symbols["R"];
    let check=|ops:&[atto_compiler::type_declarations::CandidateScalarOp]|r.candidate_scalar_program(root,16,2,3,ops);
    let ops=[Init{slot:1,kind:Int},Load{slot:1,kind:Int},Init{slot:0,kind:Bool},Seal,Load{slot:0,kind:Bool}];
    let out=check(&ops).unwrap();
    assert!(matches!(out[0],CandidateScalarInstruction::Init{slot:1,storage} if storage.offset==8));
    assert!(matches!(out[2],CandidateScalarInstruction::Init{slot:0,storage} if storage.offset==0));
    assert_eq!(out.len(),ops.len());
    assert_eq!(check(&[Load{slot:0,kind:Bool}]).unwrap_err().code,"E_UNINITIALIZED");
    assert_eq!(check(&[Init{slot:0,kind:Int}]).unwrap_err().code,"E_TYPE");
    assert_eq!(check(&[Init{slot:2,kind:Int}]).unwrap_err().code,"E_NO_FIELD");
    assert_eq!(check(&[Init{slot:0,kind:Bool},Init{slot:0,kind:Bool}]).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(check(&[Init{slot:0,kind:Bool},Seal]).unwrap_err().code,"E_UNINITIALIZED");
    assert_eq!(check(&ops[..3]).unwrap_err().code,"E_UNINITIALIZED");
    assert_eq!(check(&[ops[0],ops[2],Seal,Seal]).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(check(&[ops[0],ops[2],Seal,ops[0]]).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(r.candidate_scalar_program(r.symbols["Empty"],0,0,0,&[Seal]).unwrap().len(),1);
    assert_eq!(check(&vec![Seal;65_537]).unwrap_err().code,"E_SOURCE_LIMIT");
}

#[test]
fn scalar_construction_exhaustive_prefix_order_oracle() {
    use atto_compiler::type_declarations::{resolve_closed_source,CandidateScalarKind::*,CandidateScalarOp::*};
    let r=resolve_closed_source("define tuple P (bool,int);").unwrap();
    let root=r.symbols["P"];
    let events=[Init{slot:0,kind:Bool},Init{slot:1,kind:Int},Load{slot:0,kind:Bool},
        Load{slot:1,kind:Int},Seal,Init{slot:0,kind:Int},Load{slot:1,kind:Bool}];
    let mut cases=0usize;
    let mut accepted=0usize;
    for len in 0..=5usize {
        for code in 0..7usize.pow(len as u32) {
            let mut n=code;
            let mut trace=Vec::new();
            for _ in 0..len {trace.push(n%7);n/=7;}
            // Independent order predicate: unique initializers and seal,
            // initializers precede seal, every load follows its initializer.
            let positions=|event|trace.iter().enumerate().filter_map(|(i,&e)|(e==event).then_some(i)).collect::<Vec<_>>();
            let a=positions(0);let b=positions(1);let seal=positions(4);
            let want=a.len()==1&&b.len()==1&&seal.len()==1&&a[0]<seal[0]&&b[0]<seal[0]
                &&positions(2).iter().all(|&i|i>a[0])&&positions(3).iter().all(|&i|i>b[0])
                &&positions(5).is_empty()&&positions(6).is_empty();
            let ops=trace.iter().map(|&i|events[i]).collect::<Vec<_>>();
            assert_eq!(r.candidate_scalar_program(root,16,2,3,&ops).is_ok(),want,"trace {trace:?}");
            cases+=1;
            accepted+=usize::from(want);
        }
    }
    assert_eq!(cases,19_608);
    assert!(accepted>0);
    println!("RUST_INIT_ORDER_ORACLE cases={cases} accepted={accepted}");
}

#[test]
fn scalar_cfg_requires_must_init_and_rejects_may_reinitialization() {
    use atto_compiler::type_declarations::{
        resolve_closed_source,CandidateScalarKind::*,CandidateScalarOp::*,
        CandidateBlock,CandidateTerminator::*
    };
    let r=resolve_closed_source("define tuple P (bool,int);").unwrap();
    let root=r.symbols["P"];
    let a=Init{slot:0,kind:Bool};
    let b=Init{slot:1,kind:Int};
    let read=Load{slot:0,kind:Bool};
    let blocks=|left:Vec<_>,right:Vec<_>,tail:Vec<_>|vec![
        CandidateBlock{ops:vec![],terminator:Branch{yes:1,no:2}},
        CandidateBlock{ops:left,terminator:Goto(3)},
        CandidateBlock{ops:right,terminator:Goto(3)},
        CandidateBlock{ops:tail,terminator:Return},
    ];
    let check=|v:&[CandidateBlock]|r.candidate_scalar_cfg(root,16,2,3,v);
    assert!(check(&blocks(vec![a,b],vec![b,a],vec![read,Seal])).is_ok());
    assert_eq!(check(&blocks(vec![a],vec![],vec![read,b,Seal])).unwrap_err().code,"E_UNINITIALIZED");
    assert_eq!(check(&blocks(vec![a],vec![],vec![a,b,Seal])).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(check(&blocks(vec![a],vec![b],vec![Seal])).unwrap_err().code,"E_UNINITIALIZED");
    assert_eq!(check(&blocks(vec![a,b,Seal],vec![a,b],vec![Seal])).unwrap_err().code,"E_DUPLICATE");
    assert!(check(&blocks(vec![a,b,Seal],vec![b,a,Seal],vec![read])).is_ok());
    assert_eq!(check(&blocks(vec![a,b,Seal],vec![a,b],vec![read])).unwrap_err().code,"E_UNINITIALIZED");
    let mut malformed=blocks(vec![a,b],vec![b,a],vec![Seal]);
    malformed[1].terminator=Goto(1);
    assert_eq!(check(&malformed).unwrap_err().code,"E_UNSUPPORTED");
    malformed[1].terminator=Goto(99);
    assert_eq!(check(&malformed).unwrap_err().code,"E_UNSUPPORTED");
    malformed[1].terminator=Goto(3);
    malformed[0].terminator=Goto(1);
    assert_eq!(check(&malformed).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn scalar_cfg_diamond_agrees_with_concrete_path_checks() {
    use atto_compiler::type_declarations::{
        resolve_closed_source,CandidateScalarKind::*,CandidateScalarOp::*,
        CandidateBlock,CandidateTerminator::*
    };
    let r=resolve_closed_source("define tuple P (bool,int);").unwrap();
    let root=r.symbols["P"];
    let a=Init{slot:0,kind:Bool};let b=Init{slot:1,kind:Int};
    let read=Load{slot:0,kind:Bool};
    let choices=[vec![],vec![a],vec![b],vec![a,b],vec![b,a],vec![read],
        vec![Seal],vec![a,b,Seal],vec![b,a,Seal],vec![a,b,read,Seal]];
    let mut cases=0;let mut accepted=0;
    for l in &choices {for rr in &choices {for j in &choices {
        let left=l.iter().chain(j).copied().collect::<Vec<_>>();
        let right=rr.iter().chain(j).copied().collect::<Vec<_>>();
        let want=r.candidate_scalar_program(root,16,2,3,&left).is_ok()
            &&r.candidate_scalar_program(root,16,2,3,&right).is_ok();
        let blocks=[
            CandidateBlock{ops:vec![],terminator:Branch{yes:1,no:2}},
            CandidateBlock{ops:l.clone(),terminator:Goto(3)},
            CandidateBlock{ops:rr.clone(),terminator:Goto(3)},
            CandidateBlock{ops:j.clone(),terminator:Return},
        ];
        assert_eq!(r.candidate_scalar_cfg(root,16,2,3,&blocks).is_ok(),want,"{l:?} {rr:?} {j:?}");
        cases+=1; if want {accepted+=1;}
    }}}
    assert_eq!(cases,1000);
    assert!(accepted>0);
    println!("RUST_CFG_DIAMOND cases={cases} accepted={accepted}");
}

#[test]
fn scalar_loop_fixed_point_agrees_with_finite_concrete_reachability() {
    use atto_compiler::type_declarations::{resolve_closed_source,CandidateScalarKind::*,
        CandidateScalarOp::*,CandidateScalarOp,CandidateBlock,CandidateTerminator::*};
    let r=resolve_closed_source("define tuple P (bool,int);").unwrap();
    let root=r.symbols["P"];
    let a=Init{slot:0,kind:Bool};let b=Init{slot:1,kind:Int};
    let read=Load{slot:0,kind:Bool};
    let choices=[vec![],vec![a],vec![b],vec![a,b],vec![read],vec![Seal],
        vec![a,b,Seal],vec![Load{slot:1,kind:Int}]];
    // Independent explicit concrete-state graph oracle. Both edges feasible;
    // visit each (block, initialized mask, sealed) once.
    let oracle=|blocks:&[CandidateBlock]| {
        let mut seen=std::collections::BTreeSet::new();
        let mut pending=vec![(0usize,0u8,false)];
        while let Some((i,mut mask,mut sealed))=pending.pop() {
            if !seen.insert((i,mask,sealed)) {continue;}
            for &op in &blocks[i].ops {
                match op {
                    Init{slot,..}=>{let bit=1u8<<slot;if sealed || mask&bit!=0{return false;}mask|=bit;}
                    Load{slot,..}=>{if mask&(1u8<<slot)==0{return false;}}
                    CandidateScalarOp::Seal=>{if sealed||mask!=3{return false;}sealed=true;}
                }
            }
            match blocks[i].terminator {
                Return=>{if !sealed{return false;}}
                Goto(t)=>pending.push((t,mask,sealed)),
                Branch{yes,no}=>{pending.push((yes,mask,sealed));pending.push((no,mask,sealed));}
            }
        }
        true
    };
    let mut cases=0usize;let mut accepted=0usize;
    for entry in &choices {for body in &choices {for exit in &choices {
        let blocks=[
            CandidateBlock{ops:entry.clone(),terminator:Goto(1)},
            CandidateBlock{ops:vec![],terminator:Branch{yes:2,no:3}},
            CandidateBlock{ops:body.clone(),terminator:Goto(1)},
            CandidateBlock{ops:exit.clone(),terminator:Return},
        ];
        let want=oracle(&blocks);
        assert_eq!(r.candidate_scalar_loop_cfg(root,16,2,3,&blocks).is_ok(),want,"{blocks:?}");
        cases+=1;accepted+=usize::from(want);
    }}}
    assert_eq!(cases,512);assert!(accepted>0);
    println!("RUST_LOOP_REACHABILITY cases={cases} accepted={accepted}");
}

#[test]
fn scalar_loop_entry_backedge_keeps_empty_entry_path() {
    use atto_compiler::type_declarations::{resolve_closed_source,CandidateScalarKind::*,
        CandidateScalarOp::*,CandidateBlock,CandidateTerminator::*};
    let r=resolve_closed_source("define tuple P (bool,int);").unwrap();
    let root=r.symbols["P"];
    let a=Init{slot:0,kind:Bool};let b=Init{slot:1,kind:Int};
    let mut blocks=[
        CandidateBlock{ops:vec![a,b,Seal],terminator:Branch{yes:0,no:1}},
        CandidateBlock{ops:vec![],terminator:Return},
    ];
    assert_eq!(r.candidate_scalar_loop_cfg(root,16,2,3,&blocks).unwrap_err().code,"E_DUPLICATE");
    blocks[0].ops=vec![];
    blocks[1].ops=vec![a,b,Seal];
    assert!(r.candidate_scalar_loop_cfg(root,16,2,3,&blocks).is_ok());
    blocks[0].ops=vec![Load{slot:0,kind:Bool}];
    assert_eq!(r.candidate_scalar_loop_cfg(root,16,2,3,&blocks).unwrap_err().code,"E_UNINITIALIZED");
}

#[test]
fn candidate_ssa_phi_checks_exact_predecessors_and_edge_dominance() {
    use atto_compiler::type_declarations::{verify_candidate_ssa,CandidateScalarKind::*,
        CandidateSsaBlock,CandidateSsaDef,CandidateSsaExpr as E,CandidateSsaExit as X,CandidateSsaPhi};
    let def=|result,expr|CandidateSsaDef{result,expr};
    let mut blocks=vec![
        CandidateSsaBlock{phis:vec![],defs:vec![def(0,E::Bool(true)),def(1,E::Int(42))],exit:X::Branch{condition:0,yes:1,no:2}},
        CandidateSsaBlock{phis:vec![],defs:vec![def(2,E::Int(1))],exit:X::Goto(3)},
        CandidateSsaBlock{phis:vec![],defs:vec![def(3,E::Int(2))],exit:X::Goto(3)},
        CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:4,kind:Int,incoming:vec![(1,2),(2,3)]}],defs:vec![def(5,E::Copy{source:4,kind:Int})],exit:X::Return(5)},
    ];
    assert!(verify_candidate_ssa(&blocks,Int).is_ok());
    let mut cases=0;
    for l in 0..=5u32 {for r in 0..=5u32 {for reversed in [false,true] {
        let mut incoming=vec![(1,l),(2,r)];
        if reversed {incoming.reverse();}
        blocks[3].phis[0].incoming=incoming;
        let want=matches!(l,1|2)&&matches!(r,1|3);
        assert_eq!(verify_candidate_ssa(&blocks,Int).is_ok(),want,"{l} {r} {reversed}");
        cases+=1;
    }}}
    assert_eq!(cases,72);
    for incoming in [vec![(1,2)],vec![(1,2),(1,2)],vec![(1,2),(99,3)],vec![(1,2),(2,3),(2,3)]] {
        blocks[3].phis[0].incoming=incoming;
        assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_UNSUPPORTED");
    }
    blocks[3].phis[0].incoming=vec![(1,2),(2,3)];
    blocks[3].defs[0].expr=E::Copy{source:5,kind:Int};
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_UNINITIALIZED");
    blocks[3].defs[0].expr=E::Copy{source:4,kind:Bool};
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_TYPE");
    blocks[3].defs[0]=def(4,E::Int(0));
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_DUPLICATE");
}

#[test]
fn candidate_ssa_loop_phi_distinguishes_entry_and_latch_uses() {
    use atto_compiler::type_declarations::{verify_candidate_ssa,CandidateScalarKind::*,
        CandidateSsaBlock,CandidateSsaDef,CandidateSsaExpr as E,CandidateSsaExit as X,CandidateSsaPhi};
    let mut blocks=vec![
        CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:0,expr:E::Int(42)},CandidateSsaDef{result:1,expr:E::Bool(true)}],exit:X::Goto(1)},
        CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:2,kind:Int,incoming:vec![(0,0),(2,3)]}],defs:vec![],exit:X::Branch{condition:1,yes:2,no:3}},
        CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:3,expr:E::Copy{source:2,kind:Int}}],exit:X::Goto(1)},
        CandidateSsaBlock{phis:vec![],defs:vec![],exit:X::Return(2)},
    ];
    assert!(verify_candidate_ssa(&blocks,Int).is_ok());
    blocks[1].phis[0].incoming[1].1=2;
    assert!(verify_candidate_ssa(&blocks,Int).is_ok()); // unchanged loop-carried value
    blocks[1].phis[0].incoming[0].1=2;
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_UNINITIALIZED");
    blocks[1].phis[0].incoming[0].1=0;
    blocks[3].exit=X::Return(3);
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_UNINITIALIZED");
    blocks[3].exit=X::Return(2);
    blocks[2].exit=X::Goto(0);
    assert_eq!(verify_candidate_ssa(&blocks,Int).unwrap_err().code,"E_UNSUPPORTED");
}

#[test]
fn parallel_copy_preserves_simultaneous_values_for_all_four_cell_maps() {
    use atto_compiler::type_declarations::{candidate_parallel_copy,CandidateParallelCopy,
        CandidateCopyStep,CandidateCopySource,CandidateScalarKind};
    let locations=(0..4u32).map(|i|(i,CandidateScalarKind::Int)).collect();
    let old=[11i64,22,33,44];
    let mut cases=0usize;
    for code in 0..625usize {
        let mut n=code;
        let mut copies=Vec::new();
        let mut want=old;
        for d in 0..4usize {
            let choice=n%5;n/=5;
            if choice<4 {
                copies.push(CandidateParallelCopy{destination:d as u32,source:choice as u32});
                want[d]=old[choice];
            }
        }
        for reverse in [false,true] {
            if reverse {copies.reverse();}
            let steps=candidate_parallel_copy(&locations,&copies,4).unwrap();
            let mut actual=old;
            let mut scratch=[None;4];
            let mut writing=false;
            let mut count=0usize;
            for step in steps {
                match step {
                    CandidateCopyStep::Save{scratch:id,source,kind}=>{
                        assert!(!writing);
                        assert_eq!(kind,CandidateScalarKind::Int);
                        assert!(scratch[id].replace(actual[source as usize]).is_none());
                        count+=1;
                    }
                    CandidateCopyStep::Write{destination,source,kind}=>{
                        writing=true;
                        assert_eq!(kind,CandidateScalarKind::Int);
                        let value=match source {
                            CandidateCopySource::Location(id)=>actual[id as usize],
                            CandidateCopySource::Scratch(id)=>scratch[id].unwrap(),
                        };
                        actual[destination as usize]=value;
                    }
                }
            }
            assert_eq!(actual,want,"{copies:?}");
            assert!(candidate_parallel_copy(&locations,&copies,count).is_ok());
            if count>0 {
                assert_eq!(candidate_parallel_copy(&locations,&copies,count-1).unwrap_err().code,"E_SOURCE_LIMIT");
            }
            cases+=1;
        }
    }
    assert_eq!(cases,1250);
    println!("RUST_PARALLEL_COPY cases={cases}");
}

#[test]
fn parallel_copy_rejects_bad_types_ids_duplicates_and_checks_identity() {
    use atto_compiler::type_declarations::{candidate_parallel_copy,CandidateParallelCopy,
        CandidateCopyStep,CandidateCopySource,CandidateScalarKind::*};
    let kinds=[(0,Int),(1,Int),(2,Bool),(3,Float)].into_iter().collect();
    let c=|destination,source|CandidateParallelCopy{destination,source};
    assert!(candidate_parallel_copy(&kinds,&[c(0,0),c(2,2)],0).unwrap().is_empty());
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,1)],0).unwrap(),
        vec![CandidateCopyStep::Write{destination:0,source:CandidateCopySource::Location(1),kind:Int}]);
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,1),c(1,0)],2).unwrap().len(),4);
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,2)],2).unwrap_err().code,"E_TYPE");
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,3)],2).unwrap_err().code,"E_TYPE");
    assert_eq!(candidate_parallel_copy(&kinds,&[c(99,99)],2).unwrap_err().code,"E_NO_FIELD");
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,0),c(0,1)],2).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(candidate_parallel_copy(&kinds,&[c(0,1),c(1,0)],1).unwrap_err().code,"E_SOURCE_LIMIT");
}

#[test]
fn optimized_parallel_copy_matches_oracle_and_reuses_one_scratch() {
    use atto_compiler::type_declarations::{candidate_parallel_copy,candidate_parallel_copy_optimized,
        CandidateParallelCopy,CandidateCopyStep,CandidateCopySource,CandidateScalarKind};
    let locations=(0..4u32).map(|i|(i,CandidateScalarKind::Int)).collect();
    let old=[11i64,22,33,44];
    let execute=|steps:Vec<CandidateCopyStep>| {
        let mut v=old;let mut tmp=[None;4];let mut saves=0;
        for step in steps {
            match step {
                CandidateCopyStep::Save{scratch,source,..}=>{tmp[scratch]=Some(v[source as usize]);saves+=1;},
                CandidateCopyStep::Write{destination,source,..}=>{
                    v[destination as usize]=match source {
                        CandidateCopySource::Location(i)=>v[i as usize],
                        CandidateCopySource::Scratch(i)=>tmp[i].unwrap(),
                    };
                }
            }
        }
        (v,saves)
    };
    let mut cases=0;
    for code in 0..625usize {
        let mut n=code;let mut copies=vec![];let mut want=old;
        for d in 0..4 {let s=n%5;n/=5;if s<4{
            copies.push(CandidateParallelCopy{destination:d as u32,source:s as u32});
            want[d]=old[s];
        }}
        for rev in [false,true] {
            if rev {copies.reverse();}
            let reference=execute(candidate_parallel_copy(&locations,&copies,4).unwrap()).0;
            let plan=candidate_parallel_copy_optimized(&locations,&copies,1).unwrap();
            assert!(plan.iter().all(|p|!matches!(p,CandidateCopyStep::Save{scratch,..} if *scratch!=0)));
            let (actual,saves)=execute(plan);
            assert_eq!(actual,want);assert_eq!(actual,reference);
            assert_eq!(candidate_parallel_copy_optimized(&locations,&copies,0).is_ok(),saves==0);
            cases+=1;
        }
    }
    assert_eq!(cases,1250);
}
#[test]
fn optimized_parallel_copy_drains_chain_and_reuses_scratch_across_kinds() {
    use atto_compiler::type_declarations::{candidate_parallel_copy_optimized,CandidateParallelCopy,
        CandidateCopyStep,CandidateCopySource,CandidateScalarKind::*};
    let kinds=[(0,Int),(1,Int),(2,Bool),(3,Bool),(4,Int)].into_iter().collect();
    let c=|destination,source|CandidateParallelCopy{destination,source};
    let chain=candidate_parallel_copy_optimized(&kinds,&[c(0,1),c(1,4)],0).unwrap();
    assert_eq!(chain,vec![
        CandidateCopyStep::Write{destination:0,source:CandidateCopySource::Location(1),kind:Int},
        CandidateCopyStep::Write{destination:1,source:CandidateCopySource::Location(4),kind:Int}]);
    let cycles=candidate_parallel_copy_optimized(&kinds,&[c(0,1),c(1,0),c(2,3),c(3,2)],1).unwrap();
    let saves=cycles.iter().filter_map(|p|match p {CandidateCopyStep::Save{scratch,kind,..}=>Some((*scratch,*kind)),_=>None}).collect::<Vec<_>>();
    assert_eq!(saves,vec![(0,Int),(0,Bool)]);
    assert_eq!(candidate_parallel_copy_optimized(&kinds,&[c(0,1),c(1,0)],0).unwrap_err().code,"E_SOURCE_LIMIT");
    assert_eq!(candidate_parallel_copy_optimized(&kinds,&[c(0,2)],1).unwrap_err().code,"E_TYPE");
    assert_eq!(candidate_parallel_copy_optimized(&kinds,&[c(0,0),c(0,1)],1).unwrap_err().code,"E_DUPLICATE");
    assert_eq!(candidate_parallel_copy_optimized(&kinds,&[c(99,99)],1).unwrap_err().code,"E_NO_FIELD");
}

#[test]
fn phi_edge_lowering_splits_critical_edge_and_keeps_other_successor() {
    use atto_compiler::type_declarations::{candidate_lower_phi_edges,CandidateScalarKind::*,
        CandidateSsaBlock as B,CandidateSsaDef as D,CandidateSsaExpr as E,CandidateSsaExit as X,
        CandidateSsaPhi as P,CandidateCopyStep as S,CandidateCopySource as C};
    for condition in [false,true] {
        let blocks=[
            B{phis:vec![],defs:vec![D{result:0,expr:E::Bool(condition)},D{result:1,expr:E::Int(10)}],
                exit:X::Branch{condition:0,yes:2,no:1}},
            B{phis:vec![],defs:vec![D{result:2,expr:E::Int(20)}],exit:X::Goto(2)},
            B{phis:vec![P{result:3,kind:Int,incoming:vec![(0,1),(1,2)]}],defs:vec![],exit:X::Return(3)},
        ];
        let out=candidate_lower_phi_edges(&blocks,Int,0).unwrap();
        assert_eq!(out.len(),4);
        assert!(out[0].copies.is_empty());
        assert!(matches!(out[0].exit,X::Branch{condition:0,yes:3,no:1}));
        assert_eq!(out[3].split_edge,Some((0,2)));
        assert!(matches!(out[3].exit,X::Goto(2)));
        assert_eq!(out[3].copies,vec![S::Write{destination:3,source:C::Location(1),kind:Int}]);
        assert_eq!(out[1].copies,vec![S::Write{destination:3,source:C::Location(2),kind:Int}]);
        // Tiny independent interpreter for this acyclic fixture.
        let mut values=std::collections::BTreeMap::<u32,i64>::new();
        let mut pc=0;let mut result=None;
        for _ in 0..4 {
            for d in &out[pc].defs {
                let v=match d.expr {E::Int(v)=>v,E::Bool(v)=>if v{1}else{0},_=>panic!("fixture")};
                values.insert(d.result,v);
            }
            for s in &out[pc].copies {
                match *s {S::Write{destination,source:C::Location(src),..}=>{
                    let v=values[&src];values.insert(destination,v);
                },_=>panic!("unexpected scratch")}
            }
            match out[pc].exit {
                X::Goto(t)=>pc=t,
                X::Branch{condition,yes,no}=>pc=if values[&condition]!=0{yes}else{no},
                X::Return(v)=>{result=Some(values[&v]);break;}
            }
        }
        assert_eq!(result,Some(if condition{10}else{20}));
    }
}

#[test]
fn phi_edge_lowering_conditional_self_loop_preserves_branch_and_cycle() {
    use atto_compiler::type_declarations::{candidate_lower_phi_edges,CandidateScalarKind::*,
        CandidateSsaBlock as B,CandidateSsaDef as D,CandidateSsaExpr as E,CandidateSsaExit as X,
        CandidateSsaPhi as P,CandidateCopyStep as S};
    let mut blocks=[
        B{phis:vec![],defs:vec![D{result:0,expr:E::Bool(true)},D{result:1,expr:E::Bool(false)}],exit:X::Goto(1)},
        B{phis:vec![P{result:2,kind:Bool,incoming:vec![(0,0),(1,3)]},
                    P{result:3,kind:Bool,incoming:vec![(0,1),(1,2)]}],
            defs:vec![],exit:X::Branch{condition:2,yes:1,no:2}},
        B{phis:vec![],defs:vec![],exit:X::Return(3)},
    ];
    let out=candidate_lower_phi_edges(&blocks,Bool,1).unwrap();
    assert_eq!(out.len(),4);
    assert!(out[1].copies.is_empty());
    assert!(matches!(out[1].exit,X::Branch{condition:2,yes:3,no:2}));
    assert_eq!(out[3].split_edge,Some((1,1)));
    assert!(matches!(out[3].exit,X::Goto(1)));
    assert_eq!(out[3].copies.iter().filter(|p|matches!(p,S::Save{scratch:0,..})).count(),1);
    assert_eq!(candidate_lower_phi_edges(&blocks,Bool,0).unwrap_err().code,"E_SOURCE_LIMIT");
    blocks[1].phis[0].incoming[0].1=2;
    assert_eq!(candidate_lower_phi_edges(&blocks,Bool,1).unwrap_err().code,"E_UNINITIALIZED");
}
