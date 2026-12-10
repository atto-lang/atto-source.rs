use atto_compiler::nominal_enum_local_dispatch_v1::{compile,parse};
const SOURCE:&str=include_str!("fixtures/nominal-enum-local-v1.atto");
#[test]
fn exact_profile_and_fail_closed() {
 let d=parse(SOURCE).unwrap();assert_eq!(d.wire_type(),"atto.enum.local.v1:Work:Ready=1:Run:int=2");
 assert_eq!(d.empty_output,-7);assert!(compile(SOURCE).unwrap().starts_with(b"\0asm"));
 for source in [SOURCE.replace("Run: int = 2","Run: int = 1"),SOURCE.replace("Run: int = 2","Run: string = 2"),SOURCE.replace("receives Work","receives Other"),SOURCE.replace("ActorMail<Work>","ActorMail<Other>"),SOURCE.replace("on Work.Run(number)","on Other.Run(number)"),SOURCE.replace("println(number)","println(mail)"),SOURCE.replace("sends never","sends int"),SOURCE.replace("println(-7)","println(9223372036854775808)"),format!("{SOURCE} pub fnc extra(): int {{ return 1; }}")]{assert!(compile(&source).is_err(),"{source}");}
 assert!(atto_compiler::compile(SOURCE).is_err(),"ordinary ABI must not silently accept alternate profile");
}
