#!/usr/bin/env bash
# Harness-only tests using a stub node command. No compiler execution claim.
set -euo pipefail
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/wasm"
export CALLS="$tmp/calls"
cat > "$tmp/bin/node" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
name=${ATTO_RUST_WASM_COMPILER##*/}
name=${name%.wasm}
[[ "$ATTO_COMPILER_WASM" == "$ATTO_RUST_WASM_COMPILER" ]]
[[ "$ATTO_RUST_NATIVE_CLI" == /test/attoc ]]
if [[ "$1" == --test ]]; then
  kind=guest
else
  kind=index
  [[ "$2" == "$ATTO_RUST_WASM_COMPILER" && "$3" == "$ATTO_RUST_NATIVE_CLI" ]]
fi
printf '%s %s\n' "$name" "$kind" >> "$CALLS"
[[ "${FAIL_GUEST:-}" != "$name" || "$kind" != guest ]] || exit 7
[[ "${FAIL_INDEX:-}" != "$name" || "$kind" != index ]] || exit 9
STUB
chmod +x "$tmp/bin/node"
export PATH="$tmp/bin:$PATH"
for name in full probe compact combined full-oz probe-oz compact-oz combined-oz; do
  printf 'stub' > "$tmp/wasm/$name.wasm"
done
run_case() {
  local expected_rc=$1 expected_calls=$2
  : > "$CALLS"
  local rc=0
  bash "$script_dir/browser-size-matrix.sh" "$tmp/wasm" /test/attoc > "$tmp/output" || rc=$?
  [[ "$rc" == "$expected_rc" ]]
  [[ $(wc -l < "$CALLS") == "$expected_calls" ]]
  [[ $(grep -c '^BROWSER_SIZE_MATRIX variant=' "$tmp/output") == 8 ]]
}
run_case 0 16
export FAIL_GUEST=full FAIL_INDEX=probe
run_case 1 16
grep -Fx 'BROWSER_SIZE_MATRIX variant=full guest_exit=7 index_exit=0' "$tmp/output"
grep -Fx 'BROWSER_SIZE_MATRIX variant=probe guest_exit=0 index_exit=9' "$tmp/output"
grep -Fx 'combined-oz index' "$CALLS"
unset FAIL_GUEST FAIL_INDEX
rm "$tmp/wasm/compact.wasm"
run_case 1 14
grep -Fx 'BROWSER_SIZE_MATRIX variant=compact status=MISSING_ARTIFACT' "$tmp/output"
if bash "$script_dir/browser-size-matrix.sh" > /dev/null 2>&1; then exit 1; else [[ $? == 2 ]]; fi
echo 'MATRIX_HARNESS_PASS 4/4'
