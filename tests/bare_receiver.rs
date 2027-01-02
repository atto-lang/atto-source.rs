use atto_compiler::compile;

#[test]
fn nominal_call_and_other_methods_obey_normal_resolution() {
    let guest = |expr:String| compile(&format!(
        "define class Counter as pub mtd call(int n):int{{return n+1;}} pub mtd add(int n):int{{return n+1;}} end pub fnc main():int{{let c=new Counter();return {expr};}}"
    )).unwrap();
    for name in ["call", "add"] {
        assert_eq!(guest(format!("c.{name} 41")), guest(format!("c.{name}(41)")));
    }
}
#[test]
fn grouped_calls_keep_their_commas_and_operators() {
    let guest = |expr:&str| compile(&format!(
        "fnc add(int a,int b):int{{return a+b;}} pub fnc main():int{{return {expr};}}"
    ));
    let ordinary=guest("add(20,add(10,12))").unwrap();
    assert_eq!(ordinary,guest("add 20,(add 10,12)").unwrap());
    assert_eq!(ordinary,guest("add(20,(add 10,12))").unwrap());
    assert!(guest("add 20,add 10,12").is_err());
    assert!(guest("add(20,add 10,12)").is_err());
}

#[test]
fn grouped_identifier_and_signed_calls_preserve_tuple_disambiguation() {
    let guest = |expr: &str| compile(&format!(
        "fnc pair():Tuple<int,int>{{return (1,2);}} fnc add(int x,int y):int{{return x+y;}} pub fnc main():int{{let a=1;return {expr};}}"
    )).unwrap();
    assert_eq!(guest("(add a,41)"), guest("add(a,41)"));
    assert_eq!(guest("(add.call -1,43)"), guest("add(-1,43)"));
}

#[test]
fn next_statement_is_not_an_identifier_argument() {
    let guest = |sep: &str| compile(&format!(
        "pub fnc main():int{{let a=41;let x=a{sep}\nset a <- 42;return x;}}"
    )).unwrap();
    assert_eq!(guest(""), guest(";"));
}
