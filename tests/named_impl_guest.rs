use atto_compiler::{
    import_v2::{parse_mixed, Kind},
    lexer::lex,
    named_impl::*,
    named_impl_guest::{compile_call, compile_calls, ScalarCall, ScalarPin},
    sha256::sha256,
    static_import_graph::{ExportView, Origin, PackageId},
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(wasm: Vec<u8>, expected: impl ToString) {
    let mut child = Command::new("node")
        .args([
            "-e",
            r#"
            const mod = new WebAssembly.Module(require('fs').readFileSync(0));
            if (WebAssembly.Module.imports(mod).length) throw Error('unexpected host imports');
            const {main} = new WebAssembly.Instance(mod).exports;
            if (process.argv[1] === 'trap') {
                require('node:assert').throws(() => main(), WebAssembly.RuntimeError);
            } else if (main() !== BigInt(process.argv[1])) throw Error('wrong implementation');
        "#,
            &expected.to_string(),
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn scoped_impl_calls_link_only_the_exact_checked_provider() {
    let mut model = ExportView::new(Origin::External(PackageId::new("org.foo.model", "1.0.0", &"a".repeat(64)).unwrap()));
    for (name, kind) in [
        ("Serialize", Kind::Trait),
        ("Customer", Kind::Struct),
        ("Json", Kind::Impl),
        ("Xml", Kind::Impl),
    ] {
        model.add(name, name, kind, true).unwrap();
    }
    let goal = Obligation {
        trait_id: model.lookup("Serialize").unwrap(),
        receiver: model.lookup("Customer").unwrap(),
        arguments: vec![],
    };
    let contract = Contract {
        signature: [1; 32],
        effects: [2; 32],
        ownership: [3; 32],
        invocation: [4; 32],
        capabilities: [5; 32],
        isolation: [6; 32],
    };
    let mut registry = Registry::new(goal.clone(), contract.clone(), Policy::Extensible(vec![]), &[&model]).unwrap();
    let providers = [
        ("Json", "pub fnc encode(int x): int { return x+1; }"),
        ("Xml", "pub fnc encode(int x): int { return x+2; }"),
    ]
    .map(|(name, source)| {
        let candidate = Candidate {
            implementation: model.lookup(name).unwrap(),
            contract: contract.clone(),
            code: Specialization {
                abi: [7; 32],
                proof: [8; 32],
                artifact: sha256(source.as_bytes()),
                symbol: "encode".into(),
            },
        };
        registry.register_checked(&goal, candidate.clone(), false, &[&model]).unwrap();
        (candidate, source)
    });
    let mut scope = LexicalScope::default();
    let imports = lex("import (impls Json, Xml) from pkg org.foo.model;").unwrap();
    scope.import(&parse_mixed(&imports, 1).unwrap().0, &model).unwrap();
    assert!(scope.select(&registry, None).is_err());
    let fragment = lex("block { use impl Json; let a = customer.serialize(); }
                        block { use impl Xml; let b = customer.serialize(); }")
    .unwrap();
    let plan = scope.plan_calls(&fragment, |_, _, _| Ok(&registry)).unwrap();
    assert_eq!(plan.len(), 2);
    let mut calls: Vec<_> = plan
        .iter()
        .zip(&providers)
        .map(|(site, (candidate, source))| ScalarCall {
            site,
            receiver: 41,
            pin: ScalarPin {
                goal: &goal,
                method: "serialize",
                candidate,
                source,
            },
        })
        .collect();
    let guest = compile_calls(&calls).unwrap();
    use atto_compiler::named_impl_guest::{compile_scoped_source, CheckedMethod};
    let pins = providers.iter().rev().map(|(candidate,source)| ScalarPin {
        goal: &goal, method: "serialize", candidate, source,
    }).collect::<Vec<_>>();
    let checked = CheckedMethod {
        receiver: "customer", value: 41, method: "serialize",
        registry: &registry, providers: &pins,
    };
    let program = "import impl Json as J from pkg org.foo.model;
        import (impl Xml) from pkg:zed org.foo.model;
        block { use impl J; let a = customer.serialize(); }
        block { use impl Xml; let b = customer.serialize(); }";
    let compiled = compile_scoped_source(program, &[&model], &checked).unwrap();
    assert_eq!(compiled,guest);
    run(compiled,43);
    use atto_compiler::named_impl_guest::compile_scoped_main;
    let second = |value| CheckedMethod {
        receiver: "other", value, method: "serialize", registry: &registry, providers: &pins,
    };
    let first = || CheckedMethod { receiver: "customer", value: 41, method: "serialize", registry: &registry, providers: &pins };
    let entry = "import (impls Json, Xml) from pkg org.foo.model;
        pub fnc main(): int {
            use impl Json;
            let saved = customer.serialize();
            block { let saved = other.serialize() using impl Xml; }
            let later = other.serialize() using impl Xml;
            return saved;
        }";
    let compile_entry = |src: &str| compile_scoped_main(src, &[&model], &[second(48), first()]);
    let environment = [second(48), first()];
    let resolved = atto_compiler::named_impl_guest::plan_scoped_main(entry, &[&model], &environment).unwrap();
    assert_eq!(resolved.result_index(), 0);
    assert_eq!(resolved.sites().iter().map(|s| s.evidence.selected().declaration.as_str()).collect::<Vec<_>>(), ["Json", "Xml", "Xml"]);
    assert_eq!(resolved.emit().unwrap(), compile_entry(entry).unwrap());
    run(resolved.emit().unwrap(), 42);
    let mut tampered = pins.clone();
    tampered[0].source = "pub fnc encode(int x): int { return 0; }";
    let replaced = CheckedMethod { providers: &tampered, ..second(48) };
    assert_eq!(atto_compiler::named_impl_guest::plan_scoped_main(entry, &[&model], &[first(), replaced]).err().unwrap().code, "E_IMPL_ABI");
    run(compile_entry(&entry.replace("return saved", "return later")).unwrap(), 50);
    // Returning the first observation must not discard traps in later calls.
    run(compile_scoped_main(entry, &[&model], &[first(), second(i64::MAX)]).unwrap(), "trap");
    assert_eq!(compile_scoped_main(entry, &[&model], &[first(), first()]).unwrap_err().code, "E_AMBIGUOUS");
    for (bad, code) in [
        (entry.replace("let saved = customer.serialize();", ""), "E_UNBOUND"),
        (entry.replace("let later", "let saved"), "E_DUPLICATE"),
        (entry.replace("let later", "let customer"), "E_DUPLICATE"),
        (entry.replace("return saved;", ""), "E_SYNTAX"),
        (entry.replace("return saved;", "return saved; return later;"), "E_SYNTAX"),
        (entry.replace("return saved;", "return other;"), "E_UNBOUND"),
        (entry.replace("use impl Json;", ""), "E_UNBOUND"),
        (entry.replace("other.serialize", "other.unknown"), "E_UNBOUND"),
        (entry.replace("block {", "init {"), "E_UNSUPPORTED"),
        (entry.replace("main(): int", "main(): bool"), "E_SYNTAX"),
    ] {
        assert_eq!(compile_entry(&bad).unwrap_err().code, code, "{bad}");
    }
    assert!(compile_scoped_source(program, &[&model,&model], &checked).is_err());
    for bad in [
        program.replace("use impl Xml;", ""),
        program.replace("customer.serialize", "different.serialize"),
        program.replace("customer.serialize", "customer.other"),
        program.replace("let a", "let customer"),
        program.replace("block", "init"),
        program.replace("block { use impl J;", "use impl J; block {"),
        program.replace("org.foo.model", "org.fake.model"),
        program.replace("impl Json as J", "* as J"),
    ] {
        assert!(compile_scoped_source(&bad, &[&model], &checked).is_err(), "{bad}");
    }
    assert_eq!(guest, compile_calls(&calls).unwrap());
    run(guest, 43);
    // An unused result cannot erase a checked trap in an earlier block.
    calls[0].receiver = i64::MAX;
    run(compile_calls(&calls).unwrap(), "trap");
    calls[0].receiver = 41;
    calls.reverse();
    run(compile_calls(&calls).unwrap(), 42);
    calls[1].pin.source = providers[1].1;
    assert_eq!(compile_calls(&calls).unwrap_err().code, "E_IMPL_ABI");
    assert_eq!(compile_calls(&[]).unwrap_err().code, "E_SOURCE_LIMIT");
    for (i, site) in plan.iter().enumerate() {
        let (candidate, source) = &providers[i];
        let pin = ScalarPin {
            goal: &goal,
            method: "serialize",
            candidate,
            source,
        };
        let wasm = compile_call(site, 41, pin).unwrap();
        run(wasm, 42 + i);
        let (other, other_source) = &providers[1 - i];
        let mut stale = candidate.clone();
        stale.code.proof[0] ^= 1;
        let mut wrong_goal = goal.clone();
        wrong_goal.arguments.push(goal.receiver.clone());
        for (goal, method, candidate, source) in [
            (&goal, "serialize", candidate, *other_source),
            (&goal, "serialize", other, *other_source),
            (&goal, "serialize", &stale, *source),
            (&goal, "decode", candidate, *source),
            (&wrong_goal, "serialize", candidate, *source),
        ] {
            let err = compile_call(
                site,
                41,
                ScalarPin {
                    goal,
                    method,
                    candidate,
                    source,
                },
            )
            .unwrap_err();
            assert_eq!((err.code, err.pos), ("E_IMPL_ABI", site.pos));
        }
    }
}
