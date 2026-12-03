//! Candidate explicit nullary enum transport. Compiled module, not host proof.
use atto_compiler::compile;
const SRC: &str = include_str!("fixtures/enum-mail-pilot/receive-only.atto");

#[test]
fn enum_profile_compiles_deterministically_with_distinct_abi() {
    let wasm = compile(SRC).expect("bounded nominal enum guest");
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(wasm, compile(SRC).unwrap());
    for needle in ["actor_spawn_enum_v1", "actor_send_enum_v1",
        "actor_receive_enum_v1", "atto.actor_enum_local.v1"] {
        assert!(wasm.windows(needle.len()).any(|w| w == needle.as_bytes()), "{needle}");
    }
}

#[test]
fn wrong_family_and_missing_opt_in_never_emit_guest() {
    let wrong = SRC.replace("sink.send(Work.Ready)", "sink.send(Other.Ready)");
    assert!(compile(&wrong).is_err());
    let legacy = SRC.replace(" receives Work sends never", "");
    assert_eq!(compile(&legacy).unwrap_err().code, "E_UNSUPPORTED_TYPE");
    let nested = SRC.replace("ActorMail<Work>", "ActorMail<Option<int>>");
    assert!(compile(&nested).is_err());
    let nonexhaustive = SRC.replace("            on Work.Panic -> { stdio.println(42); }\n", "");
    assert!(compile(&nonexhaustive).is_err());
}
