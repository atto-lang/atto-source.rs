use atto_compiler::{check,lexer,parser::Parser,ast::Type};
const FACTORY:&str="fnc make_adder(int offset): fnc(int)->int { return |n| : int -> n + offset; }";
#[test]
fn scalar_replaced_factory_results_have_no_heap() {
    let source=format!("{FACTORY} pub fnc main():int {{val f=make_adder(1);val g=make_adder(10);return f(21)+g(10);}}");
    let p=Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    let typed=check::check(&p).unwrap();
    assert!(!typed.heap);
    assert!(typed.funcs.iter().any(|f|f.name=="$atto_inline_return_call"&&f.params==[Type::Int,Type::Int]));
    assert!(atto_compiler::compile(&source).unwrap().starts_with(b"\0asm"));
}
#[test]
fn unsupported_factory_shapes_fail_closed(){
    let cases=[
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+missing;} pub fnc main():int{val a=f(1);return a(41);}",
       "fnc f(int x):fnc(int)->bool{return |n|:int -> n+x;} pub fnc main():int{val a=f(1);return a(41);}",
       "fnc f(int x):fnc(int)->int{return |bool n|:int -> x;} pub fnc main():int{val a=f(1);return a(41);}",
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(true);return a(41);}",
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(1);return a;}",
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(1);val b=a;return a(41);}",
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(1);return a(41,1);}",
       "fnc f(int x,int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(1,2);return a(41);}",
       "fnc And(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=And(1);return a(41);}",
       "fnc f(int x,int And):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val a=f(1,2);return a(41);}",
       "fnc f(int x):fnc(int)->int{return |n|:int -> n+x;} pub fnc main():int{val And=f(1);return And(41);}",
    ];
    for src in cases { assert!(atto_compiler::compile(src).is_err(),"{src}"); }
}
