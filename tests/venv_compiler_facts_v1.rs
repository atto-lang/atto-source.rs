use std::process::Command;

#[test]
fn compiler_facts_are_diagnostic_only_and_not_caller_controlled() {
    let exe = env!("CARGO_BIN_EXE_attoc");
    let run = || Command::new(exe).arg("--venv-compiler-facts-v1")
        .env("ATTO_COMPILER_GIT_SHA", "forged")
        .env("ATTO_ENV_BACKEND", "wrong")
        .env("ATTO_ENV_RUNTIME_ABI", "forged")
        .output().unwrap();
    let first = run(); let second = run();
    assert!(first.status.success()); assert!(first.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout);
    let expected = format!("atto-compiler-facts-v1\nbackend=rs\nversion={}\ncompiler_host_arch={}\ncompiler_host_os={}\noutput_family=wasm-and-esm\nsource_commit=unverified\nartifact_sha256=unverified\nruntime_abi=unverified\nmemory_abi=unverified\nmemory_enforcement=unverified\nguest_aot=unverified\nguest_zero_gc=unverified\ncompiler_execution=not-authorized\n",
        env!("CARGO_PKG_VERSION"), std::env::consts::ARCH, std::env::consts::OS);
    assert_eq!(first.stdout, expected.as_bytes());
    for args in [
        ["--venv-compiler-facts-v1", "unexpected"],
        ["missing.atto", "--venv-compiler-facts-v1"],
        ["--venv-compiler-facts-v1", "--venv-compiler-facts-v1"],
    ] {
        let bad = Command::new(exe).args(args).output().unwrap();
        assert!(!bad.status.success()); assert!(bad.stdout.is_empty());
    }
}
