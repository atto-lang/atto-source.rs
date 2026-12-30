//! Actual .atto source preflight tests: NOT guest actor execution.
//! Every accepted protocol still fails closed at the Wasm emission boundary.
use atto_compiler::{actor_protocol_typestate::{inspect_source, Response}, compile};

// Exactly the Git blob used by atto-platform-conformance, not a retyped copy.
const GOOD: &str = include_str!("fixtures/actor-protocol-typestate-v1/connection-static-valid.atto");

fn rejects(src: &str, expected: &'static str) {
    let err = compile(src).expect_err("protocol source cannot emit unverified guest code");
    assert_eq!(err.code, expected, "{err}");
    assert!(err.pos.line > 0 && err.pos.col > 0, "{err}");
}

#[test]
fn connection_protocol_is_checked_from_actual_atto_tokens() {
    let proof = inspect_source(GOOD).expect("static protocol").expect("protocol declaration");
    assert_eq!(proof.completed_handles, 1);
    assert_eq!(proof.actors.get("Connection").map(String::as_str), Some("ConnectionProtocol"));
    let p = &proof.protocols["ConnectionProtocol"];
    assert_eq!(p.initial, "Disconnected");
    assert!(p.terminal.contains("Closed"));
    assert_eq!(p.transitions.len(), 5);
    assert_eq!(p.check_send(&["Disconnected".into()], "Connect").unwrap().next_states, vec!["Connected".to_string()]);
    assert_eq!(p.check_send(&["Connected".into()], "Query").unwrap().response,
        Response::Unary("QueryReply".into()));
    assert_eq!(p.check_send(&["Connected".into(), "Disconnected".into()], "Close")
        .unwrap().next_states, vec!["Closed".to_string()]);
    assert_eq!(p.check_send(&["Disconnected".into()], "Query").unwrap_err().code,
        "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");
    assert_eq!(p.check_send(&["Connected".into(), "Disconnected".into()], "Query")
        .unwrap_err().code, "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");
    assert_eq!(p.check_send(&[], "Query").unwrap_err().code, "E_PROTOCOL_UNPROVEN_STATE");
}

#[test]
fn validated_source_cannot_emit_a_fake_actor_guest() {
    rejects(GOOD, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn disconnected_query_is_a_compile_error_not_runtime_fallback() {
    let bad = GOOD.replace("disconnected.call(Connect())", "disconnected.call(Query())");
    rejects(&bad, "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");
}

#[test]
fn duplicate_or_consumed_handle_is_rejected() {
    let bad = GOOD.replace("val querying = connected.call(Query());",
        "val querying = disconnected.call(Query());");
    rejects(&bad, "E_PROTOCOL_AFFINE_HANDLE");
    let bad = GOOD.replace("val querying = connected.call(Query());",
        "val duplicate = connected;\n  val querying = connected.call(Query());");
    rejects(&bad, "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn missing_reply_and_early_completion_are_not_proven_success() {
    let bad = GOOD.replace("val (ack, connected) = await connecting?;",
        "val (ack, connected) = await not_connecting?;");
    rejects(&bad, "E_PROTOCOL_REPLY_REQUIRED");
    let bad = GOOD.replace("val connecting = disconnected.call(Connect());",
        "disconnected.complete_protocol();\n  val connecting = disconnected.call(Connect());");
    rejects(&bad, "E_PROTOCOL_TERMINAL_INCOMPLETE");
    let bad = GOOD.replace("val (ack, connected) = await connecting?;",
        "val (ack, connected) = await connecting;");
    rejects(&bad, "E_PROTOCOL_REPLY_REQUIRED");
}

#[test]
fn unknown_modes_or_nominal_response_disagreement_fail_closed() {
    let bad = GOOD.replace("replies QueryReply", "streams QueryReply");
    rejects(&bad, "E_PROTOCOL_REPLY_MISMATCH");
    let bad = GOOD.replace("on Query(Sql) -> Connected replies QueryReply",
        "on Query(Sql) -> Connected");
    rejects(&bad, "E_PROTOCOL_REPLY_REQUIRED");
    let bad = GOOD.replace("on Query(Sql) -> Connected replies QueryReply",
        "on Query(Sql) -> Connected replies QueryReply\n    on Query(Sql) -> Closed replies QueryReply");
    rejects(&bad, "E_PROTOCOL_DUPLICATE");
}

#[test]
fn wrong_nominal_implementer_is_rejected() {
    let bad = GOOD.replace("define actor Connection implements", "define class Connection implements");
    rejects(&bad, "E_PROTOCOL_IMPLEMENTATION_MISMATCH");
}

#[test]
fn declarative_state_graph_is_validated_and_bounded() {
    rejects(&GOOD.replace("terminal state Closed", "terminal state Never"), "E_PROTOCOL_STATE");
    rejects(&GOOD.replace("initial Disconnected", "initial Unknown"), "E_PROTOCOL_STATE");
    rejects(&GOOD.replace("state Connected as", "state Never as"), "E_PROTOCOL_STATE");
    rejects(&GOOD.replace("on Close -> Closed replies ClosedAck", "on Close -> Disconnected replies ClosedAck"),
        "E_PROTOCOL_STATE");
    rejects(&GOOD.replace("terminal state Closed", "terminal state Closed\n  terminal state Closed"),
        "E_PROTOCOL_DUPLICATE");
}

#[test]
fn lexical_comments_and_strings_do_not_declare_protocols() {
    let innocent = r#"
      // define protocol Hidden as
      /* define protocol Other as */
      pub fnc main(): int { val marker = "define protocol Ghost as"; return 0; }
    "#;
    assert!(inspect_source(innocent).unwrap().is_none());
}
#[test]
fn forged_protocol_handle_without_a_definition_fails_closed() {
    rejects("pub fnc main(): int { val h: ProtocolHandle<Connection,Connected> = none; return 0; }",
        "E_PROTOCOL_UNPROVEN_STATE");
}
#[test]
fn unrelated_scalar_compilation_remains_executable() {
    let bytes = compile("pub fnc main(): int { return 42; }").expect("independent scalar guest");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
}

#[test]
fn live_authority_cannot_escape_by_argument_return_or_unchecked_call() {
    rejects(&GOOD.replace("val connecting = disconnected.call(Connect());",
        "ordinary(disconnected);\n  val connecting = disconnected.call(Connect());"),
        "E_PROTOCOL_CFG_UNSUPPORTED");
    rejects(&GOOD.replace("val connecting = disconnected.call(Connect());",
        "disconnected.send(Connect());\n  val connecting = disconnected.call(Connect());"),
        "E_PROTOCOL_UNPROVEN_STATE");
    rejects(&GOOD.replace("val connecting = disconnected.call(Connect());",
        "val owned = copy! disconnected;\n  val connecting = disconnected.call(Connect());"),
        "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn a_completed_ticket_name_cannot_be_reissued() {
    let bad = GOOD.replace("val querying = connected.call(Query());",
        "val connecting = connected.call(Query());");
    rejects(&bad, "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn mutable_loan_of_a_protocol_handle_is_rejected() {
    rejects(&GOOD.replace("val disconnected = await spawn Connection();",
        "let disconnected = await spawn Connection();"),
        "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn public_protocol_visibility_spelling_is_accepted_only_as_type_contract() {
    for spelling in ["pub define protocol", "define pub protocol"] {
        let source = GOOD.replacen("define protocol", spelling, 1);
        assert!(inspect_source(&source).unwrap().is_some());
        rejects(&source, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    }
}

#[test]
fn required_nominal_reply_types_are_checked_before_successor_is_minted() {
    let typed = GOOD.replace("val (ack, connected) = await connecting?;",
        "val (ack: ConnectedAck, connected) = await connecting?;");
    assert_eq!(inspect_source(&typed).unwrap().unwrap().completed_handles, 1);
    rejects(&typed, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    let wrong = GOOD.replace("val (ack, connected) = await connecting?;",
        "val (ack: WrongAck, connected) = await connecting?;");
    rejects(&wrong, "E_PROTOCOL_REPLY_MISMATCH");
    let mutable = GOOD.replace("val (ack, connected) = await connecting?;",
        "let (ack: ConnectedAck, connected) = await connecting?;");
    rejects(&mutable, "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn identical_source_conformance_negatives_are_compiler_diagnostics() {
    for (source, code) in [
        (include_str!("fixtures/actor-protocol-typestate-v1/disconnected-query.atto"), "E_PROTOCOL_ILLEGAL_MESSAGE_STATE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/affine-reuse.atto"), "E_PROTOCOL_AFFINE_HANDLE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/missing-reply.atto"), "E_PROTOCOL_REPLY_REQUIRED"),
        (include_str!("fixtures/actor-protocol-typestate-v1/early-terminal.atto"), "E_PROTOCOL_TERMINAL_INCOMPLETE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/stream-unary-confusion.atto"), "E_PROTOCOL_REPLY_MISMATCH"),
        (include_str!("fixtures/actor-protocol-typestate-v1/wrong-actor-kind.atto"), "E_PROTOCOL_IMPLEMENTATION_MISMATCH"),
        (include_str!("fixtures/actor-protocol-typestate-v1/wrong-nominal-reply.atto"), "E_PROTOCOL_REPLY_MISMATCH"),
        (include_str!("fixtures/actor-protocol-typestate-v1/nonlinear-if.atto"), "E_PROTOCOL_CFG_UNSUPPORTED"),
        (include_str!("fixtures/actor-protocol-typestate-v1/effectful-call-argument.atto"), "E_PROTOCOL_CFG_UNSUPPORTED"),
        (include_str!("fixtures/actor-protocol-typestate-v1/handle-argument-escape.atto"), "E_PROTOCOL_AFFINE_HANDLE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/forward-declaration-only.atto"), "E_PROTOCOL_UNPROVEN_STATE"),
    ] {
        rejects(source, code);
    }
    let typed = include_str!("fixtures/actor-protocol-typestate-v1/typed-reply-static-valid.atto");
    assert_eq!(inspect_source(typed).unwrap().unwrap().completed_handles, 1);
    rejects(typed, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn forward_actor_declaration_may_match_exact_protocol_definition() {
    let src = GOOD.replace("define actor Connection implements ConnectionProtocol as end",
        concat!("declare actor Connection implements ConnectionProtocol;\n",
            "define actor Connection implements ConnectionProtocol as end"));
    assert_eq!(inspect_source(&src).unwrap().unwrap().completed_handles, 1);
    rejects(&src, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    let bad = GOOD.replace("define actor Connection implements ConnectionProtocol as end",
        concat!("define actor Connection implements ConnectionProtocol as end\n",
            "define actor Connection implements ConnectionProtocol as end"));
    rejects(&bad, "E_PROTOCOL_DUPLICATE");
}

#[test]
fn nonlinear_control_flow_never_becomes_an_accidental_linear_proof() {
    for guard in [
        "if true then",
        "loop",
        "try",
        "while true do",
        "match 1 over",
        "select",
    ] {
        let bad = GOOD.replace("val disconnected = await spawn Connection();",
            &format!("{guard}\n  val disconnected = await spawn Connection();"));
        rejects(&bad, "E_PROTOCOL_CFG_UNSUPPORTED");
    }
}

#[test]
fn early_return_and_unverified_effects_do_not_preserve_authority() {
    let early = GOOD.replace("val connecting = disconnected.call(Connect());",
        "return 1;\n  val connecting = disconnected.call(Connect());");
    rejects(&early, "E_PROTOCOL_CFG_UNSUPPORTED");
    let before_spawn = GOOD.replace("val disconnected = await spawn Connection();",
        "return 0;\n  val disconnected = await spawn Connection();");
    rejects(&before_spawn, "E_PROTOCOL_CFG_UNSUPPORTED");
    for operation in [
        "await external_task();",
        "spawn Other();",
        "unknown_side_effect();",
        "{ unrelated(); }",
    ] {
        let bad = GOOD.replace("val connecting = disconnected.call(Connect());",
            &format!("{operation}\n  val connecting = disconnected.call(Connect());"));
        rejects(&bad, "E_PROTOCOL_CFG_UNSUPPORTED");
    }
}

#[test]
fn message_payload_and_spawn_constructor_cannot_hide_affine_handles_or_effects() {
    let aliased = GOOD.replace("disconnected.call(Connect())",
        "disconnected.call(Connect(disconnected))");
    rejects(&aliased, "E_PROTOCOL_AFFINE_HANDLE");
    let side_effect = GOOD.replace("disconnected.call(Connect())",
        "disconnected.call(Connect(revoke_authority()))");
    rejects(&side_effect, "E_PROTOCOL_CFG_UNSUPPORTED");
    let field_getter = GOOD.replace("disconnected.call(Connect())",
        "disconnected.call(Connect(config.value))");
    rejects(&field_getter, "E_PROTOCOL_CFG_UNSUPPORTED");
    let bad_spawn = GOOD.replace("await spawn Connection()",
        "await spawn Connection(revoke_authority())");
    rejects(&bad_spawn, "E_PROTOCOL_CFG_UNSUPPORTED");
    let missing_parentheses = GOOD.replace("await spawn Connection()",
        "await spawn Connection");
    rejects(&missing_parentheses, "E_PROTOCOL_SYNTAX");
}

#[test]
fn unimplemented_actor_and_reserved_state_names_fail_closed() {
    let declaration_only = GOOD.replace(
        "define actor Connection implements ConnectionProtocol as end",
        "declare actor Connection implements ConnectionProtocol;");
    rejects(&declaration_only, "E_PROTOCOL_UNPROVEN_STATE");
    let reserved = GOOD.replace("initial Disconnected", "initial if");
    rejects(&reserved, "E_PROTOCOL_SYNTAX");
    let reserved_protocol = GOOD.replace("define protocol ConnectionProtocol",
        "define protocol state");
    rejects(&reserved_protocol, "E_PROTOCOL_SYNTAX");
}

#[test]
fn consumed_authority_and_settled_reply_are_invalid_after_completion() {
    let used_after = GOOD.replace(
        "closed.complete_protocol();",
        "closed.complete_protocol();\n  log(closed);");
    rejects(&used_after, "E_PROTOCOL_AFFINE_HANDLE");
    let retired_ticket = GOOD.replace(
        "closed.complete_protocol();",
        "closed.complete_protocol();\n  log(closing);");
    rejects(&retired_ticket, "E_PROTOCOL_AFFINE_HANDLE");
    let retired_earlier_ticket = GOOD.replace(
        "closed.complete_protocol();",
        "closed.complete_protocol();\n  log(connecting);");
    rejects(&retired_earlier_ticket, "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn outstanding_obligations_are_reported_at_end_of_callable() {
    let close_at = GOOD.find("  closed.complete_protocol();").unwrap();
    let no_close = format!("{}\n}}\n", &GOOD[..close_at]);
    rejects(&no_close, "E_PROTOCOL_TERMINAL_INCOMPLETE");
    let cut = GOOD.find("  val (ack, connected) = await connecting?;").unwrap();
    let pending = format!("{}\n}}\n", &GOOD[..cut]);
    rejects(&pending, "E_PROTOCOL_REPLY_REQUIRED");
}

#[test]
fn textual_protocol_handle_is_not_minted_by_an_adjacent_protocol_declaration() {
    let forged = GOOD.replace(
        "val disconnected = await spawn Connection();",
        concat!("val fake: ProtocolHandle<Connection, Connected> = none;\n",
            "  val disconnected = await spawn Connection();"));
    rejects(&forged, "E_PROTOCOL_UNPROVEN_STATE");
}

#[test]
fn union_state_send_rejects_mismatched_nominal_replies_and_cardinality() {
    let mut proof = inspect_source(GOOD).unwrap().unwrap();
    let protocol = proof.protocols.get_mut("ConnectionProtocol").unwrap();
    let rule_index = protocol.transitions.iter()
        .position(|t| t.from == "Connected" && t.message == "Close")
        .unwrap();
    protocol.transitions[rule_index].response = Response::Unary("OtherAck".into());
    let both = ["Disconnected".to_string(), "Connected".to_string()];
    assert_eq!(protocol.check_send(&both, "Close").unwrap_err().code,
        "E_PROTOCOL_REPLY_MISMATCH");
    protocol.transitions[rule_index].response = Response::Stream("DataEvent".into());
    assert_eq!(protocol.check_send(&both, "Close").unwrap_err().code,
        "E_PROTOCOL_REPLY_MISMATCH");
}


// Proposed sends/receives header, client perspective. Static preflight only.
const FILE_SESSION: &str = r#"
define protocol FileSession
    sends OpenFile
    receives OpenResult
as
    initial Unopened
    state Unopened as
        on OpenFile -> Opened replies OpenResult
    end
    terminal state Opened
end
define actor FileServer implements FileSession as end
pub fnc main(): int {
    val unopened = await spawn FileServer();
    val opening = unopened.call(OpenFile());
    val (result: OpenResult, opened) = await opening?;
    opened.complete_protocol();
    return 0;
}
"#;

#[test]
fn file_session_header_checks_same_graph_as_headerless_form() {
    let proof = inspect_source(FILE_SESSION).unwrap().unwrap();
    assert_eq!(proof.completed_handles, 1);
    let headerless = FILE_SESSION.replace("    sends OpenFile\n    receives OpenResult\n", "");
    let legacy = inspect_source(&headerless).unwrap().unwrap();
    let p = &proof.protocols["FileSession"];
    let q = &legacy.protocols["FileSession"];
    assert_eq!(p.transitions, q.transitions);
    assert_eq!(p.check_send(&["Unopened".into()], "OpenFile").unwrap().response,
        Response::Unary("OpenResult".into()));
    rejects(FILE_SESSION, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    rejects(&headerless, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn protocol_header_inventory_rejects_missing_extra_and_reversed_messages() {
    for source in [
        FILE_SESSION.replace("sends OpenFile", "sends ReadFile"),
        FILE_SESSION.replace("receives OpenResult", "receives WrongResult"),
        FILE_SESSION.replace("sends OpenFile", "sends OpenFile\n    sends ReadFile"),
        FILE_SESSION.replace("receives OpenResult", ""),
        FILE_SESSION.replace("sends OpenFile\n    receives OpenResult",
            "receives OpenFile\n    sends OpenResult"),
    ] {
        rejects(&source, "E_PROTOCOL_HEADER_MISMATCH");
    }
}

#[test]
fn duplicate_or_malformed_header_is_rejected() {
    rejects(&FILE_SESSION.replace("sends OpenFile", "sends OpenFile\n    sends OpenFile"),
        "E_PROTOCOL_DUPLICATE");
    rejects(&FILE_SESSION.replace("receives OpenResult", "receives"),
        "E_PROTOCOL_SYNTAX");
}

#[test]
fn header_does_not_bypass_affine_or_terminal_checks() {
    rejects(&FILE_SESSION.replace("unopened.call(OpenFile())", "unopened.call(ReadFile())"),
        "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");
    let end = FILE_SESSION.find("    opened.complete_protocol();").unwrap();
    rejects(&format!("{}\n}}\n", &FILE_SESSION[..end]), "E_PROTOCOL_TERMINAL_INCOMPLETE");
}

#[test]
fn header_includes_stream_elements_without_changing_cardinality() {
    let source = GOOD.replace("define protocol ConnectionProtocol as",
        "define protocol ConnectionProtocol sends Connect sends Close sends Query sends Subscribe receives ConnectedAck receives ClosedAck receives QueryReply receives DataEvent as");
    let proof = inspect_source(&source).unwrap().unwrap();
    assert_eq!(proof.protocols["ConnectionProtocol"].check_send(&["Connected".into()], "Subscribe").unwrap().response,
        Response::Stream("DataEvent".into()));
    rejects(&source, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}


// Par-inspired spelling is normalized into the existing typestate graph;
// this remains source preflight, not a new actor kind or runtime.
fn explicit_connection() -> String {
    GOOD.replace("define protocol ConnectionProtocol as",
        concat!("define protocol ConnectionProtocol\n",
            "  sends Connect, Close, Query, Subscribe\n",
            "  receives ConnectedAck, ClosedAck, QueryReply, DataEvent\n",
            "as"))
        .replace("terminal state Closed", "state Closed as\n    terminal\n  end")
}

#[test]
fn par_explicit_states_normalize_to_legacy_graph_and_preserve_runtime_gate() {
    let source = explicit_connection();
    let explicit = inspect_source(&source).unwrap().unwrap();
    let legacy = inspect_source(GOOD).unwrap().unwrap();
    let p = &explicit.protocols["ConnectionProtocol"];
    let q = &legacy.protocols["ConnectionProtocol"];
    assert_eq!(p.initial, q.initial);
    assert_eq!(p.states, q.states);
    assert_eq!(p.terminal, q.terminal);
    assert_eq!(p.transitions, q.transitions);
    assert_eq!(explicit.completed_handles, 1);
    rejects(&source, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn explicit_state_repeated_reads_preserve_successor_and_terminal_obligation() {
    let source = explicit_connection().replace(
        "val closing = still_connected.call(Close());",
        concat!("val second_query = still_connected.call(Query());\n",
            "  val (more, after_read) = await second_query?;\n",
            "  val closing = after_read.call(Close());"));
    assert_eq!(inspect_source(&source).unwrap().unwrap().completed_handles, 1);
    rejects(&source, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    rejects(&source.replace("after_read.call(Close())", "still_connected.call(Close())"),
        "E_PROTOCOL_AFFINE_HANDLE");
    rejects(&source.replace("disconnected.call(Connect())", "disconnected.call(Query())"),
        "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");
}

#[test]
fn explicit_header_and_state_rejections_are_fail_closed() {
    let source = explicit_connection();
    for bad in [
        source.replace("sends Connect, Close", "sends Connect, Connect, Close"),
        source.replace("receives ConnectedAck, ClosedAck", "receives ConnectedAck, ConnectedAck, ClosedAck"),
        source.replace("state Closed as", "terminal state Closed\n  state Closed as"),
        source.replace("state Closed as\n    terminal\n  end",
            "state Closed as\n    terminal\n  end\n  terminal state Closed"),
    ] {
        rejects(&bad, "E_PROTOCOL_DUPLICATE");
    }
    for bad in [
        source.replace("terminal\n  end", "terminal\n    on Close -> Closed replies ClosedAck\n  end"),
        source.replace("terminal\n  end", "on Close -> Closed replies ClosedAck\n    terminal\n  end"),
        source.replace("terminal\n  end", "end"),
        source.replace("-> Connected replies ConnectedAck", "-> ForeignState replies ConnectedAck"),
    ] {
        rejects(&bad, "E_PROTOCOL_STATE");
    }
    for bad in [
        source.replace("sends Connect, Close", "sends Connect,, Close"),
        source.replace("receives ConnectedAck, ClosedAck, QueryReply, DataEvent",
            "receives ConnectedAck, ClosedAck, QueryReply, DataEvent,"),
    ] {
        rejects(&bad, "E_PROTOCOL_SYNTAX");
    }
    rejects(&source.replace("sends Connect, Close, Query, Subscribe",
        "sends Connect, Close, Subscribe"), "E_PROTOCOL_HEADER_MISMATCH");
}

#[test]
fn nested_define_is_not_the_protocol_local_state_spelling() {
    rejects(&explicit_connection().replace("state Disconnected as", "define state Disconnected as"),
        "E_PROTOCOL_SYNTAX");
}

#[test]
fn shared_filesession_explicit_and_legacy_source_have_same_graph() {
    let explicit = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let legacy = include_str!("fixtures/actor-protocol-typestate-v1/file-session-legacy-equivalent.atto");
    let a = inspect_source(explicit).unwrap().unwrap();
    let b = inspect_source(legacy).unwrap().unwrap();
    assert_eq!(a.completed_handles, 1);
    assert_eq!(b.completed_handles, 1);
    let p = &a.protocols["FileSession"];
    let q = &b.protocols["FileSession"];
    assert_eq!(p.initial, q.initial);
    assert_eq!(p.states, q.states);
    assert_eq!(p.terminal, q.terminal);
    assert_eq!(p.transitions, q.transitions);
    rejects(explicit, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    rejects(legacy, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn shared_filesession_invalid_source_never_emits_guest_artifacts() {
    for (source, expected) in [
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-read-before-open.atto"), "E_PROTOCOL_ILLEGAL_MESSAGE_STATE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-read-after-close.atto"), "E_PROTOCOL_ILLEGAL_MESSAGE_STATE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-header-mismatch.atto"), "E_PROTOCOL_HEADER_MISMATCH"),
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-terminal-outgoing.atto"), "E_PROTOCOL_STATE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-foreign-target.atto"), "E_PROTOCOL_STATE"),
        (include_str!("fixtures/actor-protocol-typestate-v1/file-session-consumed-handle.atto"), "E_PROTOCOL_AFFINE_HANDLE"),
    ] {
        rejects(source, expected);
    }
}

#[test]
fn unary_session_graph_has_dual_directions_and_scoped_identity() {
    use atto_compiler::actor_protocol_typestate::SessionDirection;
    let src = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let index = inspect_source(src).unwrap().unwrap();
    let p = &index.protocols["FileSession"];
    let client = p.unary_session_graph().unwrap();
    let server = client.dual();
    assert_eq!(client.edges.len(), 6);
    assert_eq!(server.dual(), client);
    assert_eq!(client.edges.iter().filter(|e| e.direction == SessionDirection::Send).count(), 3);
    assert_eq!(server.edges.iter().filter(|e| e.direction == SessionDirection::Receive).count(), 3);
    assert!(client.edges.iter().filter(|e| e.from == client.initial).all(|e| e.message == "OpenFile"));
    assert!(client.edges.iter().all(|e| !client.terminals.contains(&e.from)));
    let mut other = p.clone();
    other.name = "DatabaseSession".into();
    let other_graph = other.unary_session_graph().unwrap();
    assert_ne!(other_graph.initial, client.initial);
    assert!(other_graph.terminals.is_disjoint(&client.terminals));
}

#[test]
fn unary_graph_normalizes_legacy_and_rejects_unsupported_or_ambiguous_rules() {
    let explicit = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let legacy = include_str!("fixtures/actor-protocol-typestate-v1/file-session-legacy-equivalent.atto");
    let a = inspect_source(explicit).unwrap().unwrap();
    let b = inspect_source(legacy).unwrap().unwrap();
    let p = &a.protocols["FileSession"];
    assert_eq!(p.unary_session_graph().unwrap(), b.protocols["FileSession"].unary_session_graph().unwrap());
    let stream = inspect_source(GOOD).unwrap().unwrap();
    assert_eq!(stream.protocols["ConnectionProtocol"].unary_session_graph().unwrap_err().code, "E_PROTOCOL_REPLY_MISMATCH");
    let mut duplicate = p.clone();
    duplicate.transitions.push(duplicate.transitions[0].clone());
    assert_eq!(duplicate.unary_session_graph().unwrap_err().code, "E_PROTOCOL_DUPLICATE");
}

#[test]
fn scoped_transition_proof_preserves_identity_and_rejects_foreign_states() {
    let src = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let index = inspect_source(src).unwrap().unwrap();
    let p = &index.protocols["FileSession"];
    let initial = p.scoped_state("Unopened").unwrap();
    assert_eq!(initial.protocol(), "FileSession");
    let opened = p.check_scoped_send(&[initial], "OpenFile").unwrap();
    assert_eq!(opened.next_states[0].name(), "Opened");
    assert_eq!(opened.response, Response::Unary("OpenResult".into()));
    let read = p.check_scoped_send(&opened.next_states, "ReadFile").unwrap();
    assert_eq!(opened.next_states, read.next_states);
    let closed = p.check_scoped_send(&read.next_states, "CloseFile").unwrap();
    assert_eq!(closed.next_states[0].name(), "Closed");
    assert_eq!(p.check_scoped_send(&closed.next_states, "ReadFile").unwrap_err().code,
        "E_PROTOCOL_ILLEGAL_MESSAGE_STATE");

    let mut foreign = p.clone();
    foreign.name = "OtherSession".into();
    let foreign_opened = foreign.scoped_state("Opened").unwrap();
    assert_eq!(p.check_scoped_send(&[foreign_opened.clone()], "ReadFile").unwrap_err().code,
        "E_PROTOCOL_UNPROVEN_STATE");
    assert_eq!(p.check_scoped_send(&[opened.next_states[0].clone(), foreign_opened], "ReadFile").unwrap_err().code,
        "E_PROTOCOL_UNPROVEN_STATE");
    assert_eq!(p.scoped_state("Unknown").unwrap_err().code, "E_PROTOCOL_UNPROVEN_STATE");
    assert_eq!(p.check_scoped_send(&[], "ReadFile").unwrap_err().code, "E_PROTOCOL_UNPROVEN_STATE");
    rejects(src, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}


#[test]
fn unary_session_graph_matches_shared_role_vectors() {
    use atto_compiler::actor_protocol_typestate::{SessionDirection, SessionNode};
    fn encode(node: &SessionNode) -> String {
        match node {
            SessionNode::State(s) => format!("state:{}:{}", s.protocol(), s.name()),
            SessionNode::Pending { from, message } => {
                format!("pending:{}:{}:{}", from.protocol(), from.name(), message)
            }
        }
    }
    let source = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let index = inspect_source(source).unwrap().unwrap();
    let client = index.protocols["FileSession"].unary_session_graph().unwrap();
    let server = client.dual();
    let mut rows = Vec::new();
    for (role, graph) in [("client", client), ("server", server)] {
        for e in graph.edges {
            let direction = match e.direction {
                SessionDirection::Send => "send",
                SessionDirection::Receive => "receive",
            };
            rows.push(format!("{role}\t{}\t{direction}\t{}\t{}", encode(&e.from), e.message, encode(&e.to)));
        }
    }
    rows.sort();
    assert_eq!(rows.len(), 12);
    let expected = include_str!("fixtures/actor-protocol-typestate-v1/file-session-unary-graph-v1.tsv");
    assert_eq!(rows.join("\n") + "\n", expected);
}

#[test]
fn checked_file_session_plan_preserves_call_await_and_terminal_order() {
    use atto_compiler::actor_protocol_typestate::SessionOperation::*;
    let source = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let checked = inspect_source(source).unwrap().unwrap();
    let steps = checked.session_steps();
    assert_eq!(steps.len(), 10);
    assert!(steps.iter().all(|step| step.site == steps[0].site));
    assert!(steps.windows(2).all(|pair| pair[0].pos.line < pair[1].pos.line));
    assert!(matches!(&steps[0].operation, Spawn { actor, initial }
        if actor == "FileServer" && initial.protocol() == "FileSession" && initial.name() == "Unopened"));
    for (pair, (request, from, response, next)) in steps[1..9].chunks_exact(2).zip([
        ("OpenFile", "Unopened", "OpenResult", "Opened"),
        ("ReadFile", "Opened", "ReadResult", "Opened"),
        ("ReadFile", "Opened", "ReadResult", "Opened"),
        ("CloseFile", "Opened", "CloseResult", "Closed"),
    ]) {
        assert!(matches!(&pair[0].operation, Call { message, states }
            if message == request && states.len() == 1 && states[0].name() == from));
        assert!(matches!(&pair[1].operation, Await { reply, successors }
            if reply == response && successors.len() == 1 && successors[0].name() == next));
    }
    assert!(matches!(&steps[9].operation, Complete { states }
        if states.len() == 1 && states[0].name() == "Closed"));
    rejects(source, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn source_plan_keeps_interleaved_spawns_of_the_same_actor_distinct() {
    let declarations = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto")
        .split_once("pub fnc main").unwrap().0;
    let source = format!("{declarations}{}", r#"
        pub fnc main(): int {
            val left = await spawn FileServer();
            val right = await spawn FileServer();
            val left_request = left.call(OpenFile());
            val right_request = right.call(OpenFile());
            val (right_reply, right_opened) = await right_request?;
            val (left_reply, left_opened) = await left_request?;
            val left_close = left_opened.call(CloseFile());
            val (left_result, left_closed) = await left_close?;
            left_closed.complete_protocol();
            val right_close = right_opened.call(CloseFile());
            val (right_result, right_closed) = await right_close?;
            right_closed.complete_protocol();
            return 0;
        }
    "#);
    let checked = inspect_source(&source).unwrap().unwrap();
    let steps = checked.session_steps();
    let left = steps[0].site;
    let right = steps[1].site;
    assert_ne!(left, right);
    assert_eq!(steps.iter().map(|step| step.site).collect::<Vec<_>>(),
        [left, right, left, right, right, left, left, left, left, right, right, right]);
    assert_eq!(checked.completed_handles, 2);
}


#[test]
fn source_plan_retains_operand_bindings_and_explicit_reply_discard() {
    use atto_compiler::actor_protocol_typestate::SessionBindings::*;
    let index = inspect_source(GOOD).unwrap().unwrap();
    let steps = index.session_steps();
    assert_eq!(steps.len(), 8);
    assert!(matches!(&steps[0].bindings, Spawn { handle } if handle == "disconnected"));
    assert!(matches!(&steps[1].bindings, Call { handle, ticket }
        if handle == "disconnected" && ticket == "connecting"));
    assert!(matches!(&steps[2].bindings, Await { ticket, reply, successor }
        if ticket == "connecting" && reply == "ack" && successor == "connected"));
    assert!(matches!(&steps[6].bindings, Await { ticket, reply, successor }
        if ticket == "closing" && reply == "_" && successor == "closed"));
    assert!(matches!(&steps[7].bindings, Complete { handle } if handle == "closed"));
    rejects(GOOD, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
}

#[test]
fn protocol_binding_names_are_distinct_in_the_sequential_plan() {
    for replacement in [
        "val (connected, connected) = await connecting?;",
        "val (connecting, connected) = await connecting?;",
        "val (disconnected, connected) = await connecting?;",
        "val (ack, _) = await connecting?;",
    ] {
        rejects(&GOOD.replace("val (ack, connected) = await connecting?;", replacement),
            "E_PROTOCOL_AFFINE_HANDLE");
    }
    rejects(&GOOD.replace("val (rows, still_connected) = await querying?;",
        "val (ack, still_connected) = await querying?;"), "E_PROTOCOL_AFFINE_HANDLE");
    rejects(&GOOD.replace("val querying = connected.call(Query());",
        "val ack = connected.call(Query());"), "E_PROTOCOL_AFFINE_HANDLE");
    rejects(&GOOD.replace("val disconnected = await spawn Connection();",
        "val _ = await spawn Connection();"), "E_PROTOCOL_AFFINE_HANDLE");
    rejects(&GOOD.replace("val connecting = disconnected.call(Connect());",
        "val _ = disconnected.call(Connect());"), "E_PROTOCOL_AFFINE_HANDLE");
}

#[test]
fn source_plan_retains_scalar_argument_tokens_and_positions() {
    use atto_compiler::lexer::Tok;
    let src = GOOD.replace("Connection();", "Connection(7, true, \"seed\");")
        .replace("Connect());", "Connect(42, 1.5, \"query\", null));")
        .replace("Query());", "Query(ack));");
    let index = inspect_source(&src).unwrap().unwrap();
    let steps = index.session_steps();
    let tokens = |i: usize| steps[i].arguments.iter().map(|a| a.token.clone()).collect::<Vec<_>>();
    assert_eq!(tokens(0), vec![Tok::Int(Some(7)), Tok::Ident("true".into()), Tok::Str("seed".into())]);
    assert_eq!(tokens(1), vec![Tok::Int(Some(42)), Tok::Float(1.5f64.to_bits()),
        Tok::Str("query".into()), Tok::Ident("null".into())]);
    assert_eq!(tokens(3), vec![Tok::Ident("ack".into())]);
    for i in [2, 4, 5, 6, 7] { assert!(tokens(i).is_empty()); }
    for i in [0, 1, 3] {
        assert!(steps[i].arguments.iter().all(|a| a.pos.line == steps[i].pos.line));
        assert!(steps[i].arguments.windows(2).all(|pair| pair[0].pos.col < pair[1].pos.col));
        assert!(steps[i].arguments[0].pos.col > steps[i].pos.col);
    }
    // Argument syntax is retained but no actor payload is typed or lowered.
    rejects(&src, "E_PROTOCOL_RUNTIME_UNSUPPORTED");
    rejects(&GOOD.replace("Query());", "Query(connected));"), "E_PROTOCOL_AFFINE_HANDLE");
    rejects(&GOOD.replace("Query());", "Query(1 + 2));"), "E_PROTOCOL_CFG_UNSUPPORTED");
}

// Every public source entrypoint must reject a statically valid protocol
// before selecting a guest emitter. No runtime admission is implied.
#[test]
fn protocol_preflight_is_shared_by_source_entrypoints() {
    use atto_compiler::{compile_js, compile_verified_strict,
        compile_namespace_file_v2, compile_js_namespace_file_v2, compile_with_imports};
    use std::path::Path;
    let expected = "E_PROTOCOL_RUNTIME_UNSUPPORTED";
    assert_eq!(compile_js(GOOD).unwrap_err().code, expected);
    assert_eq!(compile_verified_strict(GOOD).unwrap_err().code, expected);
    assert_eq!(compile_namespace_file_v2(GOOD).unwrap_err().code, expected);
    assert_eq!(compile_js_namespace_file_v2(GOOD).unwrap_err().code, expected);
    assert_eq!(compile_with_imports(GOOD, Path::new("main.atto"), |_| {
        panic!("protocol rejection must precede import loading")
    }).unwrap_err().code, expected);
}

#[test]
fn every_protocol_spawn_requires_a_tracked_owner() {
    use atto_compiler::{compile_js, compile_verified_strict, compile_with_imports};
    use std::path::Path;
    let good = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
    let expected = "E_PROTOCOL_CFG_UNSUPPORTED";
    for statement in [
        "spawn FileServer();",
        "val lost = spawn FileServer();",
        "log(await spawn FileServer());",
        "val lost = (await spawn FileServer());",
        "val lost = await spawn FileServer().other();",
    ] {
        for anchor in ["val unopened = await spawn FileServer();", "return 0;"] {
            let source = good.replace(anchor, &format!("{statement} {anchor}"));
            assert_ne!(source, good);
            assert_eq!(inspect_source(&source).unwrap_err().code, expected, "{source}");
            rejects(&source, expected);
            assert_eq!(compile_js(&source).unwrap_err().code, expected);
            assert_eq!(compile_verified_strict(&source).unwrap_err().code, expected);
            assert_eq!(compile_with_imports(&source, Path::new("session.atto"), |_| {
                panic!("must reject before import loading")
            }).unwrap_err().code, expected);
        }
    }
    let comment = good.replace("return 0;", "// spawn FileServer();\n    return 0;");
    assert_eq!(inspect_source(&comment).unwrap().unwrap().completed_handles, 1);
}
