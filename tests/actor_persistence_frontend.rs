//! Frontend and scalar codec evidence only: NOT durable process recovery.
use atto_compiler::{
    actor_persistence::{ActorStateSchema, StateScalar},
    ast::{ActorPersistenceMode, FieldMode},
    compile, lexer, parser::Parser,
};

fn parse(s: &str) -> Result<atto_compiler::ast::Program, atto_compiler::Diagnostic> {
    Parser::new(lexer::lex(s).unwrap()).parse_program()
}

#[test]
fn new_actor_modifiers_survive_parsing_and_volatiles_remain_distinct() {
    let p = parse("define durable actor A as state { let int count = 0; } end\n\
                   define persistent actor B as state { let bool active = false; } end\n\
                   define actor C as state { let int count = 0; } end\n\
                   pub fnc main(): int { return 0; }").unwrap();
    assert_eq!(p.actors.len(), 3);
    assert_eq!(p.actors[0].persistence, ActorPersistenceMode::Durable);
    assert_eq!(p.actors[1].persistence, ActorPersistenceMode::Persistent);
    assert_eq!(p.actors[2].persistence, ActorPersistenceMode::Volatile);
    assert_eq!(p.actors[0].fields[0].mode, FieldMode::ActorState);
}

#[test]
fn canonical_pub_and_legacy_visibility_are_understood() {
    for src in [
        "define pub durable actor A as end",
        "pub define durable actor A as end",
        "define pub persistent actor A as end",
    ] {
        let p = parse(src).unwrap();
        assert_eq!(p.actors.len(), 1);
        assert_ne!(p.actors[0].persistence, ActorPersistenceMode::Volatile);
    }
}

#[test]
fn modifier_collisions_and_wrong_kinds_are_diagnostics() {
    for src in [
        "define durable persistent actor A as end",
        "define persistent durable actor A as end",
        "define durable class A as end",
        "define persistent struct A as end",
    ] {
        assert_eq!(parse(src).unwrap_err().code, "E_ACTOR_PERSISTENCE_MODIFIER");
    }
}

#[test]
fn no_automatic_disk_artifact_without_implemented_runtime() {
    let durable = "define durable actor A as state { let int count = 0; } end\n\
                   pub fnc main(): int { return 0; }";
    assert_eq!(compile(durable).unwrap_err().code, "E_DURABLE_RUNTIME_UNAVAILABLE");
    let persistent = "define persistent actor A as state { let int count = 0; } end\n\
                      pub fnc main(): int { return 0; }";
    assert_eq!(compile(persistent).unwrap_err().code, "E_PERSIST_HOOKS");
}

#[test]
fn custom_durable_hooks_are_not_silently_granted_authority() {
    let src = "define durable actor A as\n\
                 save_state(): void { return; }\n\
                 end\n pub fnc main(): int { return 0; }";
    assert_eq!(compile(src).unwrap_err().code, "E_DURABLE_HOOK_OVERRIDE");
}

#[test]
fn nonpersistable_type_fails_before_disk_emission() {
    let src = "define durable actor A as state { let Socket socket = 0; } end\n\
                 pub fnc main(): int { return 0; }";
    let p = parse(src).unwrap();
    assert_eq!(ActorStateSchema::for_actor(&p.actors[0]).unwrap_err().code,
        "E_NON_PERSISTABLE_STATE");
    assert_eq!(compile(src).unwrap_err().code, "E_NON_PERSISTABLE_STATE");
}

#[test]
fn compiled_scalar_schema_is_stable_and_roundtrips_owned_values() {
    let src = "define durable actor Counter as\n\
                 state { let int count = 0; let bool enabled = false; }\n end";
    let p = parse(src).unwrap();
    let schema = ActorStateSchema::for_actor(&p.actors[0]).unwrap();
    let values = [StateScalar::Int(i64::MIN), StateScalar::Bool(true)];
    let bytes = schema.encode(&values).unwrap();
    assert_eq!(schema.decode(&bytes).unwrap(), values.to_vec());
    assert_eq!(ActorStateSchema::for_actor(&p.actors[0]).unwrap().schema_id,
        schema.schema_id);
    let mismatch = schema.encode(&[StateScalar::Bool(true), StateScalar::Int(7)]);
    assert_eq!(mismatch.unwrap_err().code, "E_PERSISTENCE_IO");
    let other = parse("define durable actor Counter as\n\
        state { let int count = 0; let bool renamed = false; }\n end").unwrap();
    assert_eq!(ActorStateSchema::for_actor(&other.actors[0])
        .unwrap().decode(&bytes).unwrap_err().code, "E_PERSIST_SCHEMA_MISMATCH");
}

#[test]
fn codec_rejects_torn_corrupt_and_noncanonical_snapshots() {
    let p = parse("define durable actor Counter as state { let bool active = true; } end").unwrap();
    let schema = ActorStateSchema::for_actor(&p.actors[0]).unwrap();
    let valid = schema.encode(&[StateScalar::Bool(true)]).unwrap();
    for cut in 0..valid.len() {
        assert!(schema.decode(&valid[..cut]).is_err(), "torn cut {cut} accepted");
    }
    let mut corrupt = valid.clone();
    corrupt[19 + 1] = 2; // invalid bool payload
    assert_eq!(schema.decode(&corrupt).unwrap_err().code, "E_PERSISTENCE_IO");
    let mut corrupt = valid.clone();
    corrupt[19] = 1; // wrong field tag
    assert_eq!(schema.decode(&corrupt).unwrap_err().code, "E_PERSISTENCE_IO");
    let mut corrupt = valid;
    let len = corrupt.len();
    corrupt[len - 1] ^= 0x40;
    assert_eq!(schema.decode(&corrupt).unwrap_err().code, "E_PERSISTENCE_IO");
}

#[test]
fn suspended_hook_signatures_are_structurally_checked_without_executing_bodies() {
    let source = r#"
define persistent actor Cart as
    state { let int count = 0; }
    susp fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<Cart>>, PersistenceError> {
        return None;
    }
    susp fnc save_state(
        ctx: PersistenceContext, snapshot: ActorStateSnapshot<Cart>
    ): Result<CheckpointReceipt, PersistenceError> {
        return 1;
    }
end
pub fnc main(): int { return 0; }
"#;
    let p = parse(source).unwrap();
    assert_eq!(p.actors[0].persistence_hooks.len(), 2);
    assert!(p.actors[0].persistence_hooks.iter().all(|hook| hook.body_provided));
    assert_eq!(p.actors[0].persistence_hooks[0].name, "load_state");
    assert_eq!(p.actors[0].persistence_hooks[1].name, "save_state");
    // Bodies are intentionally not semantically typechecked or emitted.
    let d = atto_compiler::check::check(&p).unwrap_err();
    assert_eq!(d.code, "E_PERSIST_RUNTIME_UNAVAILABLE");
}

#[test]
fn persistent_hook_declarations_without_bodies_are_not_implementations() {
    let source = r#"
define persistent actor Cart as
    susp fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<State>>, PersistenceError>;
    susp fnc save_state(
      ctx: PersistenceContext, snapshot: ActorStateSnapshot<State>
    ): Result<CheckpointReceipt, PersistenceError>;
end
pub fnc main(): int { return 0; }
"#;
    let p = parse(source).unwrap();
    assert!(p.actors[0].persistence_hooks.iter().all(|hook| !hook.body_provided));
    assert_eq!(atto_compiler::check::check(&p).unwrap_err().code, "E_PERSIST_HOOKS");
}

#[test]
fn wrong_susp_effect_or_return_signature_cannot_satisfy_persistent_trait() {
    let incorrect_return = r#"
define persistent actor Cart as
    susp fnc load_state(ctx: PersistenceContext): Result<CheckpointReceipt, PersistenceError>;
end
"#;
    assert_eq!(parse(incorrect_return).unwrap_err().code, "E_PERSIST_SIGNATURE");
    let incorrect_snapshot = r#"
define persistent actor Cart as
    susp fnc save_state(ctx: PersistenceContext, snapshot: ActorStateSnapshot<Other>):
      Result<CheckpointReceipt, PersistenceError>;
end
"#;
    assert_eq!(parse(incorrect_snapshot).unwrap_err().code, "E_PERSIST_SIGNATURE");

    // A synchronous method does not implement a suspended storage hook.
    let wrong_effect = r#"
define persistent actor Cart as
    load_state(): void { return; }
    save_state(): void { return; }
end
pub fnc main(): int { return 0; }
"#;
    let p = parse(wrong_effect).unwrap();
    assert_eq!(atto_compiler::check::check(&p).unwrap_err().code, "E_PERSIST_SIGNATURE");
}

#[test]
fn duplicate_and_illegal_suspended_hooks_fail_closed() {
    let duplicate = r#"
define persistent actor Cart as
    susp fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<Cart>>, PersistenceError>;
    susp fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<Cart>>, PersistenceError>;
end
"#;
    assert_eq!(parse(duplicate).unwrap_err().code, "E_DUPLICATE");
    let durable_override = r#"
define durable actor Cart as
    susp fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<Cart>>, PersistenceError>;
end
"#;
    assert_eq!(parse(durable_override).unwrap_err().code, "E_DURABLE_HOOK_OVERRIDE");
    let non_persistent = durable_override.replace("durable actor", "actor");
    assert_eq!(parse(&non_persistent).unwrap_err().code, "E_PERSIST_SIGNATURE");
    let other_susp_method = r#"
define persistent actor Cart as
    susp fnc generic_timer(): void { return; }
end
"#;
    assert_eq!(parse(other_susp_method).unwrap_err().code, "E_PERSIST_SIGNATURE");
}

#[test]
fn golden_scalar_wire_matches_shared_cross_backend_fixture() {
    // Golden vector: atto-platform-conformance/contracts/actor-persistence-scalar-wire-v1.json
    // This is a host serializer assertion, NOT guest AOT codegen or disk recovery.
    let p = parse(
        r#"define durable actor Counter as
    state { let int count = 0; let bool enabled = true; }
end"#
    ).unwrap();
    let schema = ActorStateSchema::for_actor(&p.actors[0]).unwrap();
    assert_eq!(schema.schema_id, 0xbd8486fc17afa1c9);
    let encoded = schema.encode(&[StateScalar::Int(100), StateScalar::Bool(true)]).unwrap();
    let hex = encoded.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
    assert_eq!(
        hex,
        "4154544f5354303101c9a1af17fc8684bd020001640000000000000002018fd7fcf2f2744e29"
    );
    assert_eq!(
        schema.decode(&encoded).unwrap(),
        vec![StateScalar::Int(100), StateScalar::Bool(true)]
    );
}

#[test]
fn suspension_aliases_preserve_persistence_gate_and_lower_susp_main() {
    for spelling in ["suspends", "susp", "⧖", "∂"] {
        let source = format!(r#"
define persistent actor Cart as
    state {{ let int count = 0; }}
    {spelling} fnc load_state(ctx: PersistenceContext):
      Result<Option<ActorStateSnapshot<Cart>>, PersistenceError> {{ return None; }}
    {spelling} fnc save_state(ctx: PersistenceContext, snapshot: ActorStateSnapshot<Cart>):
      Result<CheckpointReceipt, PersistenceError> {{ return 1; }}
end
pub fnc main(): int {{ return 0; }}
"#);
        let p = parse(&source).unwrap();
        assert_eq!(p.actors[0].persistence_hooks.len(), 2);
        assert_eq!(atto_compiler::check::check(&p).unwrap_err().code, "E_PERSIST_RUNTIME_UNAVAILABLE");
        // Every suspension spelling lowers a top-level susp main to the same
        // atto.task.v1 guest (docs/TASK_ABI_V1.md); persistence hooks above
        // remain gated by E_PERSIST_RUNTIME_UNAVAILABLE.
        let lowered = format!("{spelling} fnc main(): int {{ return 42; }}");
        let wasm = compile(&lowered).unwrap_or_else(|d| panic!("{spelling}: {d}"));
        assert!(wasm.windows(12).any(|w| w == b"atto.task.v1"), "{spelling}");
        assert_eq!(wasm, compile("suspends fnc main(): int { return 42; }").unwrap(), "{spelling}");
    }
}

#[test]
fn anonymous_actor_spawn_fails_closed_before_emission() {
    for operand in ["actor", "serial actor", "isolated durable actor", "untrusted actor"] {
        let src = format!("pub fnc main(): int {{ let a = spawn {operand} as end; return 0; }}");
        assert_eq!(parse(&src).unwrap_err().code, "E_ANONYMOUS_ACTOR_UNSUPPORTED");
        assert_eq!(compile(&src).unwrap_err().code, "E_ANONYMOUS_ACTOR_UNSUPPORTED");
    }
}

#[test]
fn mixed_ledger_checkpoint_matches_native_broker_golden_vector() {
    let p = parse(
        "define durable actor Ledger as state { let int balance = 0; let bool open = true; let int last = 0; } end",
    ).unwrap();
    let schema = ActorStateSchema::for_actor(&p.actors[0]).unwrap();
    let values = [StateScalar::Int(i64::MIN), StateScalar::Bool(true), StateScalar::Int(i64::MAX)];
    assert_eq!(schema.schema_id, 0x5974544af0efb8f9);
    let bytes = schema.encode(&values).unwrap();
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
    assert_eq!(hex, "4154544f5354303101f9b8eff04a5474590300010000000000000080020101ffffffffffffff7f4191e1156e4df645");
    assert_eq!(schema.decode(&bytes).unwrap(), values.to_vec());
    for i in 0..bytes.len() {
        assert!(schema.decode(&bytes[..i]).is_err());
        for bit in 0..8 {
            let mut corrupt = bytes.clone();
            corrupt[i] ^= 1 << bit;
            assert!(schema.decode(&corrupt).is_err(), "bit {bit} at byte {i}");
        }
    }
    // A recomputed checksum must not authorize a noncanonical boolean.
    let mut corrupt = bytes;
    corrupt[29] = 2;
    let end = corrupt.len() - 8;
    let checksum = corrupt[..end].iter().fold(0xcbf29ce484222325_u64,
        |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3));
    corrupt[end..].copy_from_slice(&checksum.to_le_bytes());
    assert!(schema.decode(&corrupt).is_err());
}
