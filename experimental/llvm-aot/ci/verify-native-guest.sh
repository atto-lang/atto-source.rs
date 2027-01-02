#!/usr/bin/env bash
# Native ELF guest conformance for the single-source Rust frontend + LLVM emitter.
# Run on exact atto-source.rs PR head after runner admission.
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd -P)"
cd "$root"
manifest="$root/experimental/llvm-aot/Cargo.toml"
command -v cargo >/dev/null
command -v clang >/dev/null
command -v readelf >/dev/null
command -v timeout >/dev/null
clang --version | head -n 1
if [[ -n "${EXPECTED_SOURCE_SHA:-}" ]]; then
  [[ "$EXPECTED_SOURCE_SHA" =~ ^[0-9a-f]{40}$ ]]
  test "$(git rev-parse HEAD)" = "$EXPECTED_SOURCE_SHA"
  git diff --quiet HEAD --
  git diff --cached --quiet HEAD --
  test "$(git write-tree)" = "$(git rev-parse 'HEAD^{tree}')"
  test -z "$(git ls-files --others --exclude-standard)"
  test -z "$(git ls-files --others --ignored --exclude-standard)"
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"
export CARGO_NET_OFFLINE=true
cargo +1.85.1 test --locked --offline --manifest-path "$manifest"
cargo +1.85.1 build --locked --offline --release --manifest-path "$manifest" --bin atto-llvm
compiler="$CARGO_TARGET_DIR/release/atto-llvm"
test -x "$compiler"
cat > "$work/positive.atto" <<'ATTO'
pub fnc main(): int { return 42; }
ATTO
"$compiler" "$work/positive.atto" -o "$work/positive.ll" --emit-llvm
"$compiler" "$work/positive.atto" -o "$work/positive-again.ll" --emit-llvm
cmp "$work/positive.ll" "$work/positive-again.ll"
grep -q 'define i32 @main()' "$work/positive.ll"
"$compiler" "$work/positive.atto" -o "$work/positive.exe"
readelf -h "$work/positive.exe" > "$work/elf-header.txt"
grep -q 'Class:[[:space:]]*ELF64' "$work/elf-header.txt"
set +e
timeout -k 3 20 "$work/positive.exe"
status=$?
set -e
if (( status != 42 )); then
  echo "LLVM_ADAPTER_GUEST_FAILED: expected native exit 42, got $status" >&2
  exit 1
fi
cat > "$work/negative.atto" <<'ATTO'
pub fnc main(): int { return not_bound; }
ATTO
printf 'keep-original-output\n' > "$work/negative.ll"
if "$compiler" "$work/negative.atto" -o "$work/negative.ll" --emit-llvm; then
  echo 'LLVM_ADAPTER_UNSAFE: invalid source compiled' >&2
  exit 1
fi
test "$(cat "$work/negative.ll")" = 'keep-original-output'
if "$compiler" "$work/negative.atto" -o "$work/negative.exe"; then
  echo 'LLVM_ADAPTER_UNSAFE: invalid source produced an executable' >&2
  exit 1
fi
test ! -e "$work/negative.exe"

# A hostile clang wrapper may exit zero after writing a 20-byte ELF magic
# prefix and marking it executable. That is NOT a valid native artifact.
# Both a previously published output and its bytes must survive rejection.
mkdir -p "$work/fakebin"
cat > "$work/fakebin/clang" <<'FAKE_CLANG'
#!/usr/bin/env bash
set -euo pipefail
output=''
while (($#)); do
  if [[ "$1" == "-o" ]]; then
    shift
    output="$1"
    break
  fi
  shift
done
test -n "$output"
cat > /dev/null
printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\003\000\076\000' > "$output"
chmod 700 "$output"
exit 0
FAKE_CLANG
chmod 700 "$work/fakebin/clang"
printf 'preserve-native-output\n' > "$work/forged.exe"
if PATH="$work/fakebin:$PATH" "$compiler" "$work/positive.atto" -o "$work/forged.exe"; then
  echo 'LLVM_ADAPTER_UNSAFE: forged ELF header accepted' >&2
  exit 1
fi
test "$(cat "$work/forged.exe")" = 'preserve-native-output'

clang -std=c11 -O2 -pthread -Wall -Wextra -Werror -c \
  "$root/experimental/llvm-aot/runtime/actor_runtime.c" -o "$work/actor_runtime.o"

# Exact-byte fixture from atto-source.llvm tests/actors/pass/188-critical-read-write.atto.
# The relocated compiler must prove parser-owned target body ranges, sealed
# state, two independent actor instances and real linked native C runtime.
actor_src="$root/experimental/llvm-aot/fixtures/188-critical-read-write.atto"
test "$(git hash-object "$actor_src")" = "74619a6330def97a21afabbc5c3cc082307720cb"
"$compiler" "$actor_src" -o "$work/actor.ll" --emit-llvm
grep -q 'define void @atto_actor_init(i32 %kind)' "$work/actor.ll"
grep -q 'define void @atto_actor_receive(i32 %kind,' "$work/actor.ll"
"$compiler" "$actor_src" -o "$work/actor.exe"
readelf -h "$work/actor.exe" > "$work/actor-elf-header.txt"
grep -q 'Class:[[:space:]]*ELF64' "$work/actor-elf-header.txt"
set +e
timeout -k 3 20 "$work/actor.exe" > "$work/actor-stdout.txt"
actor_status=$?
set -e
if (( actor_status != 0 )); then
  echo "LLVM_ADAPTER_ACTOR_FAILED: sealed-state native guest exited $actor_status" >&2
  exit 1
fi
printf '5\n7\n' > "$work/actor-expected.txt"
LC_ALL=C sort "$work/actor-stdout.txt" > "$work/actor-sorted.txt"
cmp "$work/actor-expected.txt" "$work/actor-sorted.txt"

# An incomplete forward-only actor must fail before producing any executable.
cat > "$work/unlinked-actor.atto" <<'UNLINKED_ACTOR'
use namespace counters;
declare actor Counter;
pub fnc main(): int { return 0; }
UNLINKED_ACTOR
if "$compiler" "$work/unlinked-actor.atto" -o "$work/unlinked.exe" > "$work/unlinked.log" 2>&1; then
  echo "LLVM_ADAPTER_ACTOR_UNSAFE: unresolved actor compiled" >&2
  exit 1
fi
grep -q E_UNLINKED "$work/unlinked.log"
test ! -e "$work/unlinked.exe"

# Safety regression: overflow must trap in the *actual machine code*, not
# silently wrap because the LLVM overflow bit was discarded.
cat > "$work/overflow.atto" <<'ATTO_OVERFLOW'
fnc add_one(int value): int { return value + 1; }
pub fnc main(): int { return add_one(9223372036854775807); }
ATTO_OVERFLOW
"$compiler" "$work/overflow.atto" -o "$work/overflow.exe"
ulimit -c 0
set +e
timeout -k 3 20 "$work/overflow.exe" > "$work/overflow-out.log" 2> "$work/overflow-err.log"
overflow_status=$?
set -e
# On the pinned Linux x86-64/Clang target llvm.trap is an illegal instruction.
if [[ "$overflow_status" != 132 ]]; then
  echo "LLVM_ADAPTER_OVERFLOW_UNSAFE: expected SIGILL (132), got $overflow_status" >&2
  exit 1
fi

# Compile the SAME checked native actor through an instrumented C/LLVM link.
# The wrapper adds sanitizers without modifying the Rust frontend or LLVM IR
# emitter. Native actor execution is mandatory; a C-only sanitizer compile is
# not sufficient evidence of a working guest ABI.
real_clang="$(command -v clang)"
mkdir -p "$work/sanitizer-bin"
cat > "$work/sanitizer-bin/clang" <<'SANITIZED_CLANG'
#!/usr/bin/env bash
set -euo pipefail
exec "${ATTO_REAL_CLANG:?}" -fsanitize=address,undefined -fno-omit-frame-pointer "$@"
SANITIZED_CLANG
chmod 700 "$work/sanitizer-bin/clang"
ATTO_REAL_CLANG="$real_clang" PATH="$work/sanitizer-bin:$PATH" \
  "$compiler" "$actor_src" -o "$work/actor-asan-ubsan.exe"
readelf -Ws "$work/actor-asan-ubsan.exe" > "$work/actor-sanitizers.txt"
grep -Fq '__asan_init' "$work/actor-sanitizers.txt" || {
  echo "LLVM_ADAPTER_SANITIZER_MISSING: no linked ASan runtime" >&2
  exit 1
}
ASAN_OPTIONS=detect_leaks=1:halt_on_error=1:abort_on_error=1 \
UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1 \
  timeout -k 3 20 "$work/actor-asan-ubsan.exe" > "$work/actor-sanitized-out.txt"
LC_ALL=C sort "$work/actor-sanitized-out.txt" > "$work/actor-sanitized-sorted.txt"
cmp "$work/actor-expected.txt" "$work/actor-sanitized-sorted.txt"

# SHA-identical security negatives originally authored in atto-source.llvm.
# Reject unsafe state access, mutation through read loans, escaping references,
# suspension with outstanding state loans, and unlinked actor code. Each
# negative requires its specific diagnostic and NO published LLVM/ELF artifact.
while read -r blob_sha expected_diag case_file; do
  source_file="$root/experimental/llvm-aot/fixtures/$case_file"
  [[ "$(git hash-object "$source_file")" == "$blob_sha" ]] || {
    echo "LLVM_ADAPTER_FIXTURE_DRIFT: $case_file" >&2
    exit 1
  }
  case_base="$work/${case_file%.atto}"
  if "$compiler" "$source_file" -o "$case_base.ll" --emit-llvm > "$case_base.log" 2>&1; then
    echo "LLVM_ADAPTER_UNSAFE: $case_file compiled to LLVM IR" >&2
    exit 1
  fi
  grep -Fq "$expected_diag" "$case_base.log" || {
    echo "LLVM_ADAPTER_DIAGNOSTIC_DRIFT: $case_file expected $expected_diag" >&2
    exit 1
  }
  test ! -e "$case_base.ll"
  if "$compiler" "$source_file" -o "$case_base.exe" > "$case_base.native.log" 2>&1; then
    echo "LLVM_ADAPTER_UNSAFE: $case_file compiled to executable" >&2
    exit 1
  fi
  grep -Fq "$expected_diag" "$case_base.native.log"
  test ! -e "$case_base.exe"
done <<'ATTO_NEGATIVES'
430706e827dc789ec72f8edf8949b541cc8e95d3 E_SEALED 189-target-direct-state-in-receive.atto
7db9f7e21ed60529745d572e9236534f0c42f1ff E_READONLY 191-target-critical-read-mutation.atto
bba5c474c0cdb930a3895fd500879856d0bb766d E_ESCAPE 192-target-critical-state-escape.atto
86ce87ba2101ff1bb8eb1dbf6e2738d4aa0b2e25 E_BORROW 193-target-critical-suspension.atto
f38dbb70875c6e333037cacfb597daabc0c6bb0a E_UNLINKED 194-target-unlinked-forward.atto
a5ffcbf7d3718dbc71f3b005bb7176a3c811517b E_MUTABILITY 196-target-immutable-critical-write.atto
ae6f8aef8efa5bd86fb679c9b3e06323474102d3 E_SEALED 201-target-public-sealed-state.atto
ATTO_NEGATIVES

sha256sum "$compiler" "$work/positive.ll" "$work/positive.exe" "$work/actor.ll" "$work/actor.exe"
echo 'PASS: typed frontend -> LLVM native AOT; scalar exit-42; sealed-state actor exit-0; native overflow SIGILL; 7 sealed-state fail-closed negatives; C actor compile'

# Real native checked division and eager Boolean parity. All successful
# results are compared at full i64 width in the guest before exiting 42.
run_div_case() {
  local name="$1" source="$2" expected="$3" actual
  printf '%s\n' "$source" > "$work/$name.atto"
  "$compiler" "$work/$name.atto" -o "$work/$name.exe"
  set +e
  timeout -k 3 20 "$work/$name.exe" > "$work/$name.out" 2> "$work/$name.err"
  actual=$?
  set -e
  test "$actual" = "$expected" || { echo "$name: expected $expected got $actual" >&2; exit 1; }
  test ! -s "$work/$name.out"
  if [[ "$expected" == 42 ]]; then test ! -s "$work/$name.err"; fi
}
# An unproven division can throw an ordinary error, which this adapter cannot
# lower. It must refuse the program, not trap.
run_div_case div_trunc 'fnc q(int a): int { return Integer.div_trunc(a, 3); } pub fnc main(): int { return (q(-7) == -2) ? 42 : 0; }' 42
run_div_case div_min 'fnc q(int a): int { return Integer.div_trunc(a, 1); } pub fnc main(): int { return (q(-9223372036854775808) == -9223372036854775808) ? 42 : 0; }' 42
run_div_case div_neg 'fnc q(int a): int { return Integer.div_trunc(a, -3); } pub fnc main(): int { return (q(7) == -2) ? 42 : 0; }' 42
run_div_case div_neg_one 'pub fnc main(): int { return ((Integer.div_trunc(-42, -1)) == 42) ? 42 : 0; }' 42
run_div_case eager_and 'fnc fault(int a): bool { return (a + 1) == 1; } pub fnc main(): int { if false, fault(9223372036854775807) then return 1; fi return 42; }' 132
run_div_case eager_or 'fnc fault(int a): bool { return (a + 1) == 1; } pub fnc main(): int { if true | fault(9223372036854775807) then return 42; fi return 0; }' 132
reject_div_case() {
  local name="$1" source="$2"
  printf '%s\n' "$source" > "$work/$name.atto"
  if "$compiler" "$work/$name.atto" -o "$work/$name.exe" > "$work/$name.log" 2>&1; then
    echo "$name: unproven division was admitted" >&2; exit 1
  fi
  grep -Fq 'E_UNSUPPORTED_NATIVE_EXPR: Builtin(IntDiv' "$work/$name.log"
  test ! -e "$work/$name.exe"
  test ! -L "$work/$name.exe"
}
reject_div_case div_zero 'pub fnc main(): int { return Integer.div_trunc(42, 0); }'
reject_div_case div_overflow 'pub fnc main(): int { return Integer.div_trunc(-9223372036854775808, -1); }'
reject_div_case div_dynamic 'fnc q(int a, int b): int { return Integer.div_trunc(a, b); } pub fnc main(): int { return q(42, 1); }'
echo 'NATIVE_CHECKED_DIVISION_PASS success=4 eager_boolean_controls=2 frontend_rejections=3'
