//! Parenthesized identifier-named Record literals share the existing closed
//! Record type checker and guest ABI; named CALL arguments are not yet admitted.
//! No parser-only result is claimed as guest execution.
use atto_compiler::{
    ast::{ExprKind, Program, Stmt},
    collection_types::{self, LiteralType},
    compile, lexer, parser::Parser,
};

fn parse(source: &str) -> Program {
    Parser::new(lexer::lex(source).unwrap())
        .parse_program()
        .unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn binding(source: &str) -> Program {
    parse(&format!("pub fnc main(): int {{ {source} return 0; }}"))
}

fn rejected(source: &str, code: &str) {
    let err = compile(source).expect_err("unadmitted syntax must emit no guest Wasm");
    assert_eq!(err.code, code, "{source}: {err}");
}

fn guest(source: &str) {
    let bytes = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"), "{source}");
    assert_eq!(bytes, compile(source).unwrap(), "guest codegen must be deterministic");
}

#[test]
fn tuple_grouping_empty_and_named_record_grammars_do_not_alias() {
    let p = binding(
        "let a=(); let b=(42); let c=(42,); let d=(42,true); \
         let e=(foo=42); let f=(foo=42,); let g=(foo=42,bar=true,); \
         let h={foo:42,bar:true}; let i={\"foo\" => 42}; let j={};"
    );
    let b = &p.funcs[0].body;
    assert!(matches!(&b[0], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::Tuple(items) if items.is_empty())));
    assert!(matches!(&b[1], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::Int(Some(42)))));
    assert!(matches!(&b[2], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::Tuple(items) if items.len()==1)));
    assert!(matches!(&b[3], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::Tuple(items) if items.len()==2)));
    for (i, stmt) in b.iter().enumerate().take(8).skip(4) {
        assert!(matches!(stmt, Stmt::Bind {init,..}
            if matches!(&init.kind,ExprKind::Record(_))), "record at {i}");
    }
    assert!(matches!(&b[8], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::Map(_))));
    assert!(matches!(&b[9], Stmt::Bind {init,..}
        if matches!(&init.kind,ExprKind::EmptyBraces)));
}

#[test]
fn parenthesized_record_and_braced_record_share_exact_typed_shape() {
    let p = binding("let a=(z=true,foo=42); let b={foo:42,z:true};");
    let typed = collection_types::analyze(&p).unwrap();
    assert_eq!(typed.len(), 2);
    assert_eq!(typed[0].value.ty, typed[1].value.ty);
    assert_eq!(typed[0].value.ty, LiteralType::Record(vec![
        ("foo".into(),LiteralType::Int),
        ("z".into(),LiteralType::Bool)
    ]));
    assert_eq!(typed[0].value.source_to_record_slot, vec![1,0]);
    assert_eq!(typed[1].value.source_to_record_slot, vec![0,1]);
    assert_eq!(typed[0].value.children.len(),2);
}

#[test]
fn inferred_named_record_and_explicit_record_type_are_identical() {
    let p = binding("let a=(name=\"star\",count=5); let b: Record=(name=\"star\",count=5);");
    let typed = collection_types::analyze(&p).unwrap();
    assert_eq!(typed.len(),2);
    assert_eq!(typed[0].value.ty, typed[1].value.ty);
    assert_eq!(typed[0].value.ty, LiteralType::Record(vec![
        ("count".into(),LiteralType::Int),
        ("name".into(),LiteralType::String)
    ]));
}

#[test]
fn empty_tuple_is_never_a_record_and_bare_braces_need_context() {
    let p = binding("let t=(); let r: Record={}; let m: Map<string,int>={};");
    let typed = collection_types::analyze(&p).unwrap();
    assert_eq!(typed.len(),3);
    assert_eq!(typed[0].value.ty,LiteralType::Tuple(vec![]));
    assert_eq!(typed[1].value.ty,LiteralType::Record(vec![]));
    assert_eq!(typed[2].value.ty,LiteralType::Map(
        Box::new(LiteralType::String),Box::new(LiteralType::Int)));
    let p = binding("let x={};");
    assert_eq!(collection_types::analyze(&p).unwrap_err().code,"E_INFER");
    let p = binding("let x: Record=();");
    assert_eq!(collection_types::analyze(&p).unwrap_err().code,"E_TYPE");
    let p = binding("let x: Tuple={};");
    assert_eq!(collection_types::analyze(&p).unwrap_err().code,"E_INFER");
}

#[test]
fn named_record_mixes_duplicates_and_quoted_labels_reject_before_wasm() {
    for (expr, code) in [
        ("(foo=1,foo=2)","E_DUPLICATE"),
        ("(foo=1,2)","E_LITERAL_KIND"),
        ("(foo=1,\"bar\"=2)","E_LITERAL_KIND"),
        ("(\"foo\"=1)","E_LITERAL_KIND"),
        ("(foo=1,,bar=2)","E_LITERAL_KIND"),
        ("(foo=1, (bar=2))","E_LITERAL_KIND"),
    ] {
        rejected(&format!("pub fnc main():int {{let y={expr};return 0;}}"),code);
    }
}

#[test]
fn named_call_arguments_and_record_expansion_stay_distinct_fail_closed() {
    let src="fnc f(int foo):int {return foo;} pub fnc main():int {return f(foo=1);}";
    rejected(src,"E_UNSUPPORTED");
    rejected("fnc f(int foo):int {return foo;} pub fnc main():int {let r=(foo=1);return f(...r);}", "E_UNSUPPORTED");
    let p=parse("fnc f(int foo):int {return foo;} pub fnc main():int {return f((foo=1));}");
    assert!(matches!(&p.funcs[1].body[0],Stmt::Return(Some(e),_)
        if matches!(&e.kind,ExprKind::Call(name,args)
            if name=="f" && args.len()==1 &&
               matches!(&args[0].kind,ExprKind::Record(fields) if fields.len()==1))));
}

#[test]
fn adjacent_generic_close_and_assignment_preserve_type_and_comparison_tokens() {
    // Lexer emits Ge for adjacent '>='; only type parsing is allowed
    // to split it into '>' plus '='.
    let p = binding(
        "let m:Map<string,int>={}; let n:Map<string,List<int>>={}; \
         let a:Array<int>=[]; let comparison=3>=2;"
    );
    let typed = collection_types::analyze(&p).unwrap();
    assert_eq!(typed.len(), 3);
    assert_eq!(typed[0].value.ty, LiteralType::Map(
        Box::new(LiteralType::String), Box::new(LiteralType::Int)));
    assert_eq!(typed[1].value.ty, LiteralType::Map(
        Box::new(LiteralType::String),
        Box::new(LiteralType::List(Box::new(LiteralType::Int)))));
    assert_eq!(typed[2].value.ty,
        LiteralType::Array(Box::new(LiteralType::Int)));
    assert!(matches!(&p.funcs[0].body[3], Stmt::Bind {init,..}
        if matches!(&init.kind, ExprKind::Binary(..))));
    guest("pub fnc main():int {return 3>=2 ? 42 : 0;}");
}

#[test]
fn duplicate_checkers_agree_across_parens_braces_and_constant_maps() {
    for literal in [
        "(foo=1,foo=2)",
        "(café=1,café=2)",
        "{\"foo\" => 1,\"foo\" => 2}",
        "{1 => true,1 => false}",
    ] {
        rejected(
            &format!("pub fnc main():int {{let value={literal};return 0;}}"),
            "E_DUPLICATE",
        );
    }
    for literal in [
        "{foo:1,\"foo\":2}",
        "{\"foo\":1,foo:2}",
        "{foo:1,'foo' => 2}",
    ] {
        rejected(&format!("pub fnc main():int {{let value={literal};return 0;}}"),
                 "E_LITERAL_KIND");
    }
    // Identifier equality is exact and case sensitive: neither runtime nor
    // compiler may normalize or fold distinct names into one slot.
    guest("pub fnc main():int {let r=(Foo=40,foo=2);return r.Foo+r.foo;}");
    guest("pub fnc main():int {let r=(café=40,cafe=2);return r.café+r.cafe;}");
}

#[test]
fn parser_rejects_ambiguous_nested_and_mixed_named_syntax() {
    for literal in [
        "(foo=1,bar)",
        "(foo=1,bar==2)",
        "(foo=1,if=2)",
        "(foo=1,\"bar\"=2)",
        "(foo=1,bar=2,3)",
    ] {
        rejected(
            &format!("pub fnc main():int {{let r={literal};return 0;}}"),
            "E_LITERAL_KIND",
        );
    }
    rejected("pub fnc main():int {let r=(\"\"=42);return 0;}", "E_LITERAL_KIND");
    rejected(
        "pub fnc main():int {let r=(__atto_closed_record_shape_0=42);return 0;}",
        "E_RESERVED",
    );
    rejected(
        "pub fnc main():int {let r=(foo=1,bar=[1,2]);return 0;}",
        "E_UNSUPPORTED",
    );
}

#[test]
fn parenthesized_record_budget_is_bounded_and_fails_before_guest_creation() {
    let many = (0..1025usize)
        .map(|i| format!("field_{i}=1"))
        .collect::<Vec<_>>()
        .join(",");
    rejected(
        &format!("pub fnc main():int {{let r=({many});return 0;}}"),
        "E_SOURCE_LIMIT",
    );
    // Backend's fixed closed-scalar layout is intentionally narrower than
    // the parser budget. It must reject rather than overflow guest storage.
    let nine = (0..9usize)
        .map(|i| format!("field_{i}=1"))
        .collect::<Vec<_>>()
        .join(",");
    rejected(
        &format!("pub fnc main():int {{let r=({nine});return 0;}}"),
        "E_UNSUPPORTED",
    );
    let eight = (0..8usize)
        .map(|i| format!("field_{i}=1"))
        .collect::<Vec<_>>()
        .join(",");
    guest(&format!(
        "pub fnc main():int {{let r=({eight});return r.field_0+41;}}"
    ));
}

#[test]
fn format_grammar_does_not_reinterpret_call_argument_binders() {
    let cases = [
        "fnc f(int a):int {return a;} pub fnc main():int {return f(a=1);}",
        "fnc f(int a):int {return a;} pub fnc main():int {return f(a:1);}",
        "fnc f(int a):int {return a;} pub fnc main():int {return f(...(a=1));}",
        "pub fnc main():int {stdio.println(value=42);return 0;}",
    ];
    for src in cases {
        rejected(src, "E_UNSUPPORTED");
    }
}

#[test]
fn parenthesized_record_compiles_via_existing_owned_scalar_guest_abi() {
    for src in [
        "pub fnc main():int {let y=(foo=\"star\",abc=5);return y.abc;}",
        "pub fnc main():int {let y=(foo=42);return y.foo;}",
        "pub fnc main():int {let a=(foo=40,bar=2);let b={bar:2,foo:40};return a.foo+b.bar;}",
        "pub fnc main():int {let mut r=(foo=1,bar=2);r[\"foo\"]=40;return r.foo+r.bar;}",
        "pub fnc main():int {val mut Record r=(foo=1);r.foo=42;return r[\"foo\"];}",
    ] {
        guest(src);
    }
}

#[test]
fn wrong_context_and_nested_owned_fields_do_not_bypass_guest_types() {
    rejected("pub fnc main():int {let m:Map<string,int>=(foo=1);return 0;}","E_TYPE");
    rejected("pub fnc main():int {let y=(foo=(bar=1));return 0;}","E_UNSUPPORTED");
    rejected("pub fnc main():int {let y=(foo=1,bar=[1,2]);return 0;}","E_UNSUPPORTED");
}

#[test]
fn lexical_capture_matches_explicit_record_ast_and_type() {
    let p = binding("const name = \"Alice\"; const age = 42; val a = {:name,:age}; val b = {name:name,age:age};");
    let Stmt::Bind {init,..} = &p.funcs[0].body[2] else {panic!("missing capture")};
    let ExprKind::Record(fields) = &init.kind else {panic!("not a Record")};
    assert_eq!(fields.len(),2);
    assert_eq!(fields[0].0,"name");
    assert!(matches!(&fields[0].1.kind, ExprKind::Var(n) if n=="name"));
    assert!(matches!(&fields[1].1.kind, ExprKind::Var(n) if n=="age"));
    let typed = collection_types::analyze(&p).unwrap();
    let a = typed.iter().find(|b| b.name == "a").expect("missing typed Record a");
    let b = typed.iter().find(|b| b.name == "b").expect("missing typed Record b");
    assert_eq!(a.value.ty, b.value.ty);
    assert_eq!(a.value.source_to_record_slot, b.value.source_to_record_slot);
}

#[test]
fn lexical_capture_compiles_checked_scalar_record() {
    guest("pub fnc main(): int { const name=\"Alice\"; const age=42; val z={:name,:age}; stdio.println(z.name); return z[\"age\"]; }");
    guest("pub fnc main(): int { val age=40; val z={:age,offset:2}; return z.age+z.offset; }");
}

#[test]
fn lexical_capture_rejects_duplicate_mixed_and_nonidentifier_items() {
    for (expr,code) in [
        ("{:age,age:1}","E_DUPLICATE"),
        ("{:age,\"x\"=>1}","E_LITERAL_KIND"),
        ("{\"x\"=>1,:age}","E_LITERAL_KIND"),
    ] {
        rejected(&format!("pub fnc main(): int {{ const age=42; val z={expr}; return 0; }}"),code);
    }
    for expr in ["{:age.value}","{:42}","{:return}","{:missing}"] {
        let s=format!("pub fnc main(): int {{ const age=42; val z={expr}; return 0; }}");
        assert!(compile(&s).is_err(),"{s}");
    }
}

#[test]
fn parenthesized_capture_is_record_including_anonymous_call_argument() {
    for expr in ["{:name,:age}", "(:name,:age)", "{foo:5,:name,:age}", "(foo=5,:name,:age)", "(:age,)"] {
        let p = binding(&format!("const name=\"Alice\"; const age=42; val z={expr}; sink(z); sink({expr});"));
        let Stmt::Bind {init,..} = &p.funcs[0].body[2] else {panic!("missing binding")};
        let ExprKind::Record(fields) = &init.kind else {panic!("not a Record")};
        let Stmt::Expr(call) = &p.funcs[0].body[4] else {panic!("missing call")};
        let ExprKind::Call(_,args) = &call.kind else {panic!("not a call")};
        assert_eq!(args.len(),1);
        let ExprKind::Record(anonymous) = &args[0].kind else {panic!("not an anonymous Record")};
        assert_eq!(fields.iter().map(|f|&f.0).collect::<Vec<_>>(),
                   anonymous.iter().map(|f|&f.0).collect::<Vec<_>>());
    }
}

#[test]
fn parenthesized_capture_uses_existing_scalar_record_lowering() {
    for expr in ["{foo:5,:name,:age}", "(foo=5,:name,:age)", "(:name,:age)"] {
        guest(&format!("pub fnc main(): int {{ const name=\"Alice\"; const age=42; val z={expr}; return z.age; }}"));
    }
}

#[test]
fn parenthesized_capture_rejects_duplicate_positional_and_path_items() {
    for (expr, code) in [
        ("(:age,age=1)", "E_DUPLICATE"),
        ("(age=1,:age)", "E_DUPLICATE"),
        ("(:age,5)", "E_LITERAL_KIND"),
    ] {
        rejected(&format!("pub fnc main():int {{ const age=42; val z={expr}; return 0; }}"),code);
    }
    for expr in ["(:age.value)", "(:42)", "(:return)", "(:missing)"] {
        let source=format!("pub fnc main():int {{ const age=42; val z={expr}; return 0; }}");
        assert!(compile(&source).is_err(),"{source}");
    }
}

#[test]
fn nested_brace_capture_and_positional_arguments_preserve_record_ast() {
    let p = binding("val v={x:42}; val r={v:v}; sink(v,{:v},{:r,:v});");
    let Stmt::Expr(call) = &p.funcs[0].body[2] else {panic!("missing call")};
    let ExprKind::Call(name,args) = &call.kind else {panic!("not a call")};
    assert_eq!(name,"sink");
    assert_eq!(args.len(),3);
    assert!(matches!(&args[0].kind, ExprKind::Var(n) if n=="v"));
    assert!(matches!(&args[1].kind, ExprKind::Record(fields)
        if fields.len()==1 && fields[0].0=="v" &&
           matches!(&fields[0].1.kind,ExprKind::Var(n) if n=="v")));
    assert!(matches!(&args[2].kind, ExprKind::Record(fields)
        if fields.len()==2 && fields[0].0=="r" && fields[1].0=="v"));
    let p = binding("val v={x:42}; val r={v:{:v}};");
    let Stmt::Bind {init,..} = &p.funcs[0].body[1] else {panic!("missing binding")};
    assert!(matches!(&init.kind,ExprKind::Record(outer)
        if outer.len()==1 && outer[0].0=="v" &&
           matches!(&outer[0].1.kind,ExprKind::Record(inner)
             if inner.len()==1 && inner[0].0=="v")));
}
#[test]
fn bare_rhs_capture_and_nested_duplicate_do_not_compile() {
    for expression in ["{v: :v}", "{v:{:v,v:v}}", "{v:v,:v}"] {
        let source=format!("pub fnc main():int {{ const v=42; val r={expression}; return 0; }}");
        assert!(compile(&source).is_err(),"{source}");
    }
}

#[test]
fn normalized_record_marker_and_inferred_forms_share_typed_shape() {
    let p = binding("const name=\"Alice\"; const age=30; val a=(name:\"Alice\",age:30); val b=(:,name:\"Alice\",age:30); val c=(name=\"Alice\",age=30); val d=(:,name=\"Alice\",age=30); val e=(:,name,age); val f=(:, :name,:age);");
    let typed = collection_types::analyze(&p).unwrap();
    let records = ["a","b","c","d","e","f"].map(|name| typed.iter().find(|b| b.name==name).unwrap());
    for r in &records {
        assert_eq!(r.value.ty,records[0].value.ty);
        assert_eq!(r.value.source_to_record_slot,records[0].value.source_to_record_slot);
    }
    assert_eq!(records[0].value.ty,LiteralType::Record(vec![
        ("age".into(),LiteralType::Int),("name".into(),LiteralType::String)]));
    for expression in ["(age:42)","(:,age:42)","(age=42)","(:,age=42)","(:,age)","(:, :age)"] {
        guest(&format!("pub fnc main():int {{ const age=42; val r={expression}; return r.age; }}"));
    }
}
#[test]
fn normalized_record_marker_distinguishes_empty_and_nested_products() {
    let p=binding("val a=(:); val b=(); val c=(:,inner:(:,x:42)); sink((:,x:42),(:));");
    let Stmt::Bind{init,..}=&p.funcs[0].body[0] else {panic!("missing record")};
    assert!(matches!(&init.kind,ExprKind::Record(fields) if fields.is_empty()));
    let Stmt::Bind{init,..}=&p.funcs[0].body[1] else {panic!("missing tuple")};
    assert!(matches!(&init.kind,ExprKind::Tuple(fields) if fields.is_empty()));
    let Stmt::Bind{init,..}=&p.funcs[0].body[2] else {panic!("missing nested record")};
    assert!(matches!(&init.kind,ExprKind::Record(fields) if fields.len()==1 &&
        matches!(&fields[0].1.kind,ExprKind::Record(inner) if inner.len()==1 && inner[0].0=="x")));
    let Stmt::Expr(call)=&p.funcs[0].body[3] else {panic!("missing call")};
    assert!(matches!(&call.kind,ExprKind::Call(_,args) if args.len()==2 &&
        args.iter().all(|arg|matches!(&arg.kind,ExprKind::Record(_)))));
}
#[test]
fn normalized_record_marker_rejects_duplicate_and_positional_fields() {
    for (expression,code) in [("(:,)","E_LITERAL_KIND"),("(:,42)","E_LITERAL_KIND"),
        ("(:,x,x:2)","E_DUPLICATE"),("(:,x,:x)","E_DUPLICATE"),
        ("(:,x:1,x=2)","E_DUPLICATE"),("(:,x:1,2)","E_LITERAL_KIND"),
        ("(:,\"first name\"=1)","E_LITERAL_KIND"),("(x:1,2)","E_LITERAL_KIND")] {
        rejected(&format!("pub fnc main():int {{ const x=1; val r={expression}; return 0; }}"),code);
    }
}

#[test]
fn unmarked_record_commitment_never_falls_back_to_tuple_or_map() {
    for expression in ["(:v,v)", "(:v,r)", "{:v,r}", "{outer:(:v,r)}"] {
        let source=format!("pub fnc main():int {{ const v=40; const r=2; val b={expression}; return 0; }}");
        assert!(Parser::new(lexer::lex(&source).unwrap()).parse_program().is_err(),"{source}");
        assert!(compile(&source).is_err(),"{source}");
    }
    for expression in ["(:v,:r)", "(:,v,r)", "(:, :v,r)", "{:v,:r}"] {
        guest(&format!("pub fnc main():int {{ const v=40; const r=2; val b={expression}; return b.v+b.r; }}"));
    }
}

#[test]
fn brace_colon_record_shapes_and_scalar_guest() {
    let p = binding("const name=\"Alice\"; const age=42; val a={:,name,age}; val b={:,:name,:age}; val c={:,name:name,age=age};");
    let typed = collection_types::analyze(&p).unwrap();
    let records = ["a","b","c"].map(|name| typed.iter().find(|b| b.name==name).unwrap());
    for r in &records {
        assert_eq!(r.value.ty, records[0].value.ty);
        assert_eq!(r.value.source_to_record_slot, records[0].value.source_to_record_slot);
    }
    for expression in ["{:,age}", "{:,:age}", "{:,age:42}", "{:,age=42}",
        "{:,\n age,\n}", "{:,\n :age,\n}"] {
        guest(&format!("pub fnc main():int {{ const age=42; val r={expression}; return r.age; }}"));
    }
}

#[test]
fn brace_colon_record_parser_preserves_kind_and_exact_labels() {
    let p = binding("val a={:}; val b={}; val c={:,empty:{:},\"first-name\"=42}; sink({:},{:,x=42});");
    let Stmt::Bind{init,..}=&p.funcs[0].body[0] else {panic!("missing Record")};
    assert!(matches!(&init.kind,ExprKind::Record(fields) if fields.is_empty()));
    let Stmt::Bind{init,..}=&p.funcs[0].body[1] else {panic!("missing contextual braces")};
    assert!(matches!(&init.kind,ExprKind::EmptyBraces));
    let Stmt::Bind{init,..}=&p.funcs[0].body[2] else {panic!("missing nested Record")};
    assert!(matches!(&init.kind,ExprKind::Record(fields)
        if fields.len()==2 && fields[0].0=="empty" && fields[1].0=="first-name"
        && matches!(&fields[0].1.kind,ExprKind::Record(inner) if inner.is_empty())));
    let Stmt::Expr(call)=&p.funcs[0].body[3] else {panic!("missing call")};
    assert!(matches!(&call.kind,ExprKind::Call(_,args) if args.len()==2 &&
        args.iter().all(|arg|matches!(&arg.kind,ExprKind::Record(_)))));
}

#[test]
fn brace_colon_record_rejects_malformed_fields_and_map_items() {
    for expression in ["{:,}", "{:,42}", "{:,age,:age}", "{:age,other}",
        "{:,age,\"age\"=1}", "{:,\"x\":1}", "{:,age=>1}", "{:,age\nother}"] {
        let source=format!("pub fnc main():int {{ const age=42; const other=1; val r={expression}; return 0; }}");
        assert!(Parser::new(lexer::lex(&source).unwrap()).parse_program().is_err(),"{source}");
    }
    let source="pub fnc main():int {val r={:,missing};return 0;}";
    assert!(compile(source).is_err());
}
