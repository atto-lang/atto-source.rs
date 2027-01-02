//! Actual compiler refinement against exhaustive small direct-call graphs.
use std::io::Write;
use std::process::{Command, Stdio};

fn acyclic_from(edges: u16, node: usize, path: u8) -> bool {
    let bit = 1u8 << node;
    if path & bit != 0 { return false; }
    (0..3).all(|target| edges & (1 << (node * 3 + target)) == 0 ||
        acyclic_from(edges, target, path | bit))
}

#[test]
fn all_three_function_call_graphs_match_noalloc_admission_and_execute() {
    let mut positives = 0;
    let mut negatives = 0;
    for edges in 0u16..512 {
        for eligible in 0u8..8 {
            let mut source = String::from("@noalloc\n@nocopy\n");
            for node in 0..3 {
                let mut terms = vec!["x".to_owned(), (1u32 << node).to_string()];
                for callee in 0..3 {
                    if edges & (1 << (node * 3 + callee)) != 0 {
                        terms.push(format!("f{callee}(x)"));
                    }
                }
                if eligible & (1 << node) == 0 {
                    terms.push("Integer.div_trunc(x, 2)".to_owned());
                }
                source.push_str(&format!("fnc f{node}(int x): int {{ return {}; }}\n", terms.join(" | ")));
            }
            source.push_str("pub fnc main(): int { return f0(8) | (f1(8) <<< 4) | (f2(8) <<< 8); }");
            let expected = eligible == 7 && (0..3).all(|n| acyclic_from(edges,n,0));
            let result = atto_compiler::compile(&source);
            if !expected {
                let error = result.expect_err("unproven graph emitted guest");
                assert_eq!(error.code, "E_NOALLOC", "edges={edges} eligible={eligible}: {error}");
                assert_eq!((error.pos.line, error.pos.col), (1, 1));
                negatives += 1;
                continue;
            }
            let bytes = result.unwrap_or_else(|e| panic!("eligible graph denied: edges={edges}: {e:?}"));
            // Each root encodes its complete reachable set in a distinct nibble.
            // A dropped or misdirected call can no longer hide behind x | x.
            let mut expected_value = 0u32;
            for root in 0..3 {
                let mut reachable = 1u32 << root;
                loop {
                    let before = reachable;
                    for node in 0..3 {
                        if reachable & (1 << node) != 0 {
                            reachable |= u32::from((edges >> (node * 3)) & 7);
                        }
                    }
                    if before == reachable { break; }
                }
                expected_value |= (8 | reachable) << (4 * root);
            }
            let js = r#"
                const assert=require('node:assert/strict');
                const bytes=require('node:fs').readFileSync(0);
                assert(WebAssembly.validate(bytes));
                let p=8;
                while(p<bytes.length){
                  const id=bytes[p++]; assert([0,1,3,6,7,10].includes(id));
                  let n=0,s=0,b;
                  do{assert(p<bytes.length&&s<=28);b=bytes[p++];n+=(b&127)*2**s;s+=7;}while(b&128);
                  assert(p+n<=bytes.length);p+=n;
                }
                assert.equal(p,bytes.length);
                const m=new WebAssembly.Module(bytes);
                assert.deepEqual(WebAssembly.Module.imports(m),[]);
                const g=new WebAssembly.Instance(m,{});
                assert.equal(g.exports.main(),BigInt(process.argv[1]));
                if(g.exports.panic_code)assert.equal(g.exports.panic_code.value,0);
            "#;
            let mut child = Command::new("node").args(["-e",js]).arg(expected_value.to_string())
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().expect("Node is required for actual guest execution");
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let out=child.wait_with_output().unwrap();
            assert!(out.status.success(), "guest failed: edges={edges}: {}", String::from_utf8_lossy(&out.stderr));
            positives += 1;
        }
    }
    assert_eq!((positives,negatives),(25,4071));
    println!("NOALLOC_CALLGRAPH_GUEST_PASS positive={positives} negative={negatives}");
}
