#!/usr/bin/env bash
# Atto source.rs: real Rust-native + Rust-wasm32 compiler -> Atto guest Wasm.
# The test must run on the exact PR head; no JS source compiler is accepted.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$root"
if [[ -n "${EXPECTED_SOURCE_SHA:-}" ]]; then
  [[ "$EXPECTED_SOURCE_SHA" =~ ^[0-9a-f]{40}$ ]]
  test "$(git rev-parse HEAD)" = "$EXPECTED_SOURCE_SHA"
  git diff --quiet HEAD --
  git diff --cached --quiet HEAD --
  test "$(git write-tree)" = "$(git rev-parse 'HEAD^{tree}')"
  test -z "$(git ls-files --others --exclude-standard)"
fi
command -v cargo
command -v node
node --version
rustc +1.85.1 --version
rustup target list --installed --toolchain 1.85.1 | grep -Fxq wasm32-unknown-unknown
export CARGO_NET_OFFLINE=true
# Use the site's current reproducible optimization profile; fail closed if
# the compiled compiler exceeds the 1-MiB web-distribution size budget.
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
RUSTUP_TOOLCHAIN=1.85.1 node scripts/verify-browser-cargo-tests.mjs
cargo +1.85.1 check --locked --offline --all-targets
cargo +1.85.1 test --locked --offline --lib \
  --test alloc_foundations_compiler_owned --test stdlib_native_guest \
  --test borrow_export_l3 --test browser_project_v1 --test relative_file_imports \
  --test actor_persistence_frontend --test direct_lambda --test direct_lambda_audit --test lambda_hardening --test lambda_stack_budget \
  --test bare_callable_root_v1 --test callable_body_styles --test inline_method_body_matrix \
  --test named_static_call_v1 --test return_first_callable_syntax \
  --test ownership_arrow_token_boundary --test unsafe_g0_current_main
cargo +1.85.1 build --locked --offline --release --bin attoc
cargo +1.85.1 rustc --locked --offline --release --lib \
  --target wasm32-unknown-unknown -- -C link-arg=--max-memory=67108864
compiler="$root/target/wasm32-unknown-unknown/release/atto_compiler.wasm"
test -s "$compiler"
node scripts/verify-browser-release.mjs "$compiler"
node --test tests/browser-symbols.test.mjs
node scripts/profile-browser-compiler.mjs "$compiler"
export ATTO_RUST_WASM_COMPILER="$compiler"
export ATTO_RUST_NATIVE_CLI="$root/target/release/attoc"
node --test tests/rust_browser_compiler_e2e.mjs tests/browser_project_v1_wasm.test.mjs
ATTOC="$ATTO_RUST_NATIVE_CLI" node tests/testing-scalar-browser-compiler.mjs
node --test tests/browser-compiler-loader.test.mjs
node tests/browser-e2e.mjs
node tests/explicit-scalar-set-guest.mjs
actual_bytes="$(wc -c < "$compiler")"
if (( actual_bytes > 1048576 )); then
  echo "E_COMPILER_SIZE: Rust browser compiler exceeds 1 MiB: $actual_bytes bytes" >&2
  exit 1
fi
sha256sum "$compiler" "$ATTO_RUST_NATIVE_CLI"
echo "PASS: exact Rust compiler source -> real wasm32 compiler -> real executed Atto guest Wasm"
