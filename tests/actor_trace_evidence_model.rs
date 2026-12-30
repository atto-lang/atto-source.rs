//! Finite evidence classification reference, not a runtime or producer proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Evidence {
    DiagnosticOnly,
    OnlineGuestCandidate,
}

#[derive(Clone, Copy)]
enum Mutation {
    None,
    IgnoreSubject,
    IgnoreFlags,
    IgnoreEmission,
}

fn classify(
    backend: &str,
    subject: &str,
    emission: &str,
    flags: [bool; 6],
    mutation: Mutation,
) -> Evidence {
    let compiler = matches!(backend, "java" | "llvm" | "net" | "rust" | "wasm" | "forge");
    if !compiler
        || (subject != "compiled_atto_guest" && !matches!(mutation, Mutation::IgnoreSubject))
        || (!flags.into_iter().all(|flag| flag) && !matches!(mutation, Mutation::IgnoreFlags))
        || (emission != "online_linearization_points"
            && !matches!(mutation, Mutation::IgnoreEmission))
    {
        Evidence::DiagnosticOnly
    } else {
        Evidence::OnlineGuestCandidate
    }
}

#[test]
fn exhaustive_classification_and_mutation_controls() {
    let backends = [
        "java",
        "llvm",
        "net",
        "rust",
        "wasm",
        "forge",
        "attomq",
        "reference",
    ];
    let subjects = ["compiled_atto_guest", "runtime_host", "reference_model"];
    let emissions = [
        "online_linearization_points",
        "reconstructed_after_quiescence",
    ];
    let mutations = [
        Mutation::IgnoreSubject,
        Mutation::IgnoreFlags,
        Mutation::IgnoreEmission,
    ];
    let mut classes = [0usize; 2];
    let mut killed = [0usize; 3];
    let mut total = 0usize;
    for (b, backend) in backends.into_iter().enumerate() {
        for (s, subject) in subjects.into_iter().enumerate() {
            for (e, emission) in emissions.into_iter().enumerate() {
                for mask in 0u8..64 {
                    let flags = std::array::from_fn(|i| mask & (1 << i) != 0);
                    // Independent truth-table oracle over the enumerated coordinates.
                    let expected = if b < 6 && s == 0 && e == 0 && mask == 63 {
                        Evidence::OnlineGuestCandidate
                    } else {
                        Evidence::DiagnosticOnly
                    };
                    let actual = classify(backend, subject, emission, flags, Mutation::None);
                    assert_eq!(actual, expected, "case {b}/{s}/{e}/{mask}");
                    classes[usize::from(actual == Evidence::OnlineGuestCandidate)] += 1;
                    total += 1;
                    for (i, mutation) in mutations.into_iter().enumerate() {
                        if classify(backend, subject, emission, flags, mutation) != expected {
                            killed[i] += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(total, 3072);
    assert_eq!(classes, [3066, 6]);
    assert_eq!(killed, [12, 378, 6]);
    println!("ACTOR_TRACE_EVIDENCE_REFERENCE_PASS cases={total} classes={classes:?} mutation_differences={killed:?}");
}

#[test]
fn unsupported_backend_and_missing_receipts_fail_closed() {
    for backend in ["js", "cranelift", "atto", "realtime", "hdl", "", "JAVA"] {
        assert_eq!(
            classify(
                backend,
                "compiled_atto_guest",
                "online_linearization_points",
                [true; 6],
                Mutation::None
            ),
            Evidence::DiagnosticOnly
        );
    }
    for missing in 0..6 {
        let mut flags = [true; 6];
        flags[missing] = false;
        assert_eq!(
            classify(
                "rust",
                "compiled_atto_guest",
                "online_linearization_points",
                flags,
                Mutation::None
            ),
            Evidence::DiagnosticOnly
        );
    }
}
