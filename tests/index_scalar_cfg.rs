use atto_compiler::{compile,compile_with_scalar_cfg};
const CHAIN:&str="fnc increment(int input): int { return input + 1; }\nfnc twice(int input): int { return input + input; }\nfnc main(): int { return twice(increment(10)); }\n";
const BRANCH:&str="fnc main():int{if true{return 42;}else{return 7;}}";
#[test]
fn actual_emission_boundary_and_determinism(){
    for (src,unit) in [(CHAIN,"src/scalar_chain.atto"),(BRANCH,"src/branch.atto")] {
        let (bytes,receipt)=compile_with_scalar_cfg(src,unit).unwrap();
        assert_eq!(bytes,compile(src).unwrap());
        assert_eq!(receipt,compile_with_scalar_cfg(src,unit).unwrap().1);
        assert!(receipt.contains("\"schema\":\"atto-index-scalar-cfg-v1\""));
        assert!(receipt.contains(&atto_compiler::sha256::hex_digest(src.as_bytes())));
        assert!(receipt.contains(if src==CHAIN{"\"op\":\"Call\""}else{"\"op\":\"branch\""}));
    }
}
#[test]
fn rejects_unsupported_or_invalid_without_receipt(){
    for src in ["fnc main():int{return true;}","fnc main():int{return missing;}",
                "fnc main():int{while true { } return 42;}",
                "fnc main():int{stdio.println(42);return 0;}",
                "import square from \"./math.atto\"; fnc main():int{return square(7);}"]{
        assert!(compile_with_scalar_cfg(src,"src/main.atto").is_err(),"{src}");
    }
    for unit in ["","../main.atto","a//b","a\\b","/main.atto","a:b"]{
        assert!(compile_with_scalar_cfg(CHAIN,unit).is_err(),"{unit}");
    }
}
