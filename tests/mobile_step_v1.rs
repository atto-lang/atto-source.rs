use atto_compiler::{compile,mobile_step_v1};
const GOOD:&str="pub fnc counter_step(int count, int command): int { if command eq 1 then return 0; else return count + 1; fi } pub fnc main(): int {return 0;}";
#[test] fn closed_pilot(){
 let normal=compile(GOOD).unwrap();
 let mobile=mobile_step_v1::compile(GOOD).unwrap();
 assert!(!normal.windows(19).any(|w|w==b"atto_mobile_step_v1"));
 assert!(mobile.windows(19).any(|w|w==b"atto_mobile_step_v1"));
 assert_eq!(mobile,mobile_step_v1::compile(GOOD).unwrap());
}
#[test] fn rejects_outside_profile(){
 for s in [
 GOOD.replacen("pub fnc","fnc",1),
 GOOD.replace("int command","bool command"),
 GOOD.replace("return count + 1;","while true { } return count;"),
 GOOD.replace("return count + 1;","return counter_step(count, command);"),
 GOOD.replace("return count + 1;","stdio.println(count); return count;"),
 GOOD.replace("main()","main(int x)"),
 format!("{GOOD} fnc other(): int {{return 0;}}"),
 ] {assert!(mobile_step_v1::compile(&s).is_err(),"{s}");}
}
