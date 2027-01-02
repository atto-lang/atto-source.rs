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
command -v npm
node --version
rustc +1.85.1 --version
rustup target list --installed --toolchain 1.85.1 | grep -Fxq wasm32-unknown-unknown
export CARGO_NET_OFFLINE=true
# Build as the Play site does: optimize for size, then run the pinned wasm-opt.
# The site refuses a compiler over 4 MiB, so the optimized file must fit.
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
cargo +1.85.1 test --locked --offline --lib
cargo +1.85.1 build --locked --offline --release --bin attoc
cargo +1.85.1 rustc --locked --offline --release --lib \
  --target wasm32-unknown-unknown -- -C link-arg=--max-memory=67108864
plain="$root/target/wasm32-unknown-unknown/release/atto_compiler.wasm"
test -s "$plain"
tools="$(mktemp -d)"
trap 'rm -rf "$tools"' EXIT
cp ci/browser-optimizer/package.json ci/browser-optimizer/package-lock.json "$tools/"
npm ci --prefix "$tools" --ignore-scripts --no-audit --no-fund
compiler="$root/target/wasm32-unknown-unknown/release/atto_compiler.optimized.wasm"
# Keep this command equal to the one in the Play site's build.
node --stack-size=8000 "$tools/node_modules/binaryen/bin/wasm-opt" -Oz \
  --enable-bulk-memory --enable-sign-ext --enable-mutable-globals \
  --enable-nontrapping-float-to-int --enable-reference-types --enable-multivalue \
  "$plain" -o "$compiler"
max_bytes=4194304
actual_bytes="$(wc -c < "$compiler" | tr -d ' ')"
echo "COMPILER_SIZE plain=$(wc -c < "$plain" | tr -d ' ') optimized=$actual_bytes limit=$max_bytes"
if (( actual_bytes > max_bytes )); then
  echo "E_COMPILER_SIZE: optimized browser compiler is over the limit: $actual_bytes > $max_bytes bytes" >&2
  exit 1
fi
export ATTO_RUST_WASM_COMPILER="$compiler"
export ATTO_RUST_NATIVE_CLI="$root/target/release/attoc"
node --test tests/rust_browser_compiler_e2e.mjs
node tests/explicit-scalar-set-guest.mjs
sha256sum "$plain" "$compiler" "$ATTO_RUST_NATIVE_CLI"
echo "PASS: exact Rust compiler source -> optimized wasm32 compiler -> real executed Atto guest Wasm"
