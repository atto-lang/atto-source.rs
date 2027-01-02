#!/usr/bin/env bash
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
pkg=@org.project.math
for i in 1 2; do
    echo "pub fnc bump(int x): int { return x + $i; }" >dep.atto
    "$CC_ATTO" --emit-library pkg "$pkg" dep.atto "v$i" >"pin$i"
    ar rcs "v$i.a" "v$i/library.o"
done
cmp v1/library.atto.h v2/library.atto.h
echo 'pub fnc bump(): int { return 42; }' >dep.atto
"$CC_ATTO" --emit-library pkg "$pkg" dep.atto bad
rm dep.atto
echo 'pub fnc main(): int { return bump(41); }' >app.atto
"$CC_ATTO" --use-header pkg:zed "$pkg" v1/library.atto.h app.atto app.o
nm -u app.o | grep '__atto_sc01_.*_bump$'
if cc -Wl,-z,text app.o bad/library.o -o wrong 2>err; then exit 1; fi
grep -q '__atto_sc01_.*_bump' err
for i in 1 2; do
    cc -Wl,-z,text app.o "v$i.a" -o app
    result=0
    ./app || result=$?
    test "$result" = "$((41+i))"
done
if "$CC_ATTO" --use-header pkg "$pkg" bad/library.atto.h app.atto refused.o 2>err; then exit 1; fi
grep call_arity err
test ! -e refused.o

# A compatible replacement still needs a fresh pin. Compute the expected
# value independently of the compiler's hashing code.
hash() { sha256sum "$1" | cut -d' ' -f1; }
pin=$(printf 'atto-native-pair-v1:%s:%s' "$(hash v1/library.atto.h)" "$(hash v1/library.o)" | sha256sum | cut -d' ' -f1)
test "$pin" = "$(cat pin1)"
test "$pin" != "$(cat pin2)"
reject_pair() {
    if "$CC_ATTO" --use-pinned pkg "$pkg" "$pin" "$1" "$2" app.atto denied 2>err; then exit 1; fi
    test ! -e denied
}
reject_pair v1/library.atto.h v2/library.o
grep -q 'pin mismatch' err
reject_pair bad/library.atto.h v1/library.o
ln -s v1/library.o symlink.o
reject_pair v1/library.atto.h symlink.o
grep -q non-symlink err
"$CC_ATTO" --use-pinned pkg:zed "$pkg" "$pin" v1/library.atto.h v1/library.o app.atto checked
cmp checked/library.o v1/library.o
rm v1/library.o
cc -Wl,-z,text checked/app.o checked/library.o -o pinned
result=0
./pinned || result=$?
test "$result" = 42

# The original consumer still links when the public surface grows.
echo 'pub fnc other(): int { return 0; } pub fnc bump(int x): int { return x + 3; }' >extra.atto
"$CC_ATTO" --emit-library pkg "$pkg" extra.atto extra
rm extra.atto
cc -Wl,-z,text app.o extra/library.o -o extended
result=0
./extended || result=$?
test "$result" = 44

# Check backwards compatibility of legacy symbol names with an
# independently assembled v1 header and native C provider.
sed 's/v2:baseline:/v1:/' v1/library.atto.h >legacy.h
"$CC_ATTO" --use-header pkg "$pkg" legacy.h app.atto legacy.o
echo "long long __atto_sc01_$(hash legacy.h)_bump(long long x) { if(x>__LONG_LONG_MAX__-4) __builtin_trap(); return x+4; }" >provider.c
cc -Wl,-z,text legacy.o provider.c -o legacy
result=0
./legacy || result=$?
test "$result" = 45

# Reconstruct v2 independently and exercise both ABI directions with C.
target=$(sed -n 's/.*"target":"\([^"]*\)".*/\1/p' v1/library.atto.h)
test -n "$target"
abi=atto-sc01-v2:baseline:checked-i64-by-value:sync:nonblocking:noheap:may-trap
identity=$(printf '%s|%s|zed|%s' "$abi" "$target" "$pkg" | sha256sum | cut -d' ' -f1)
signature=$(printf '__atto_sc01_v2_%s|bump|1' "$identity" | sha256sum | cut -d' ' -f1)
symbol=__atto_sc01_v2_${signature}_bump
cat >client.c <<C
#include <stdint.h>
extern int64_t $symbol(int64_t);
int main(void) {
    return $symbol(INT64_C(9007199254740993)) != INT64_C(9007199254740994)
        || $symbol(INT64_MIN) != INT64_MIN + 1;
}
C
cc -Wl,-z,text client.c checked/library.o -o client
./client
cat >provider.c <<C
#include <stdint.h>
int64_t $symbol(int64_t x) {
    if (x > INT64_MAX - 5) __builtin_trap();
    return x + 5;
}
C
cc -Wl,-z,text app.o provider.c -o external
result=0
./external || result=$?
test "$result" = 46

# Two providers may publish the same dotted identity. Only selected
# functions are visible, even if their libraries export more.
echo 'pub fnc twice(int x): int { return x*2; } pub fnc secret(): int { return 0; }' >other.atto
other=$("$CC_ATTO" --emit-library pkg:internal "$pkg" other.atto internal)
rm other.atto
first=("$pin" v1/library.atto.h checked/library.o)
second=("$other" internal/library.atto.h internal/library.o)
cat >multi.atto <<'SRC'
// import fnc secret from pkg:internal @org.project.math;
/* leading /* nested */ comment */
import fnc twice from pkg:internal '@org.project.math';
import fnc bump from pkg @org.project.math;
pub fnc main(): int { return twice(bump(20)); }
SRC
"$CC_ATTO" --use-packages multi.atto selected "${first[@]}" "${second[@]}"
sed 's/from pkg @/from pkg:zed @/' multi.atto >explicit.atto
"$CC_ATTO" --use-packages explicit.atto reversed "${second[@]}" "${first[@]}"
cmp selected/app.o reversed/app.o
cc -Wl,-z,text selected/*.o -o multi
result=0
./multi || result=$?
test "$result" = 42
deny_import() {
    if "$CC_ATTO" --use-packages negative.atto rejected "$@" 2>err; then exit 1; fi
    test ! -e rejected
}
sed 's/return twice(bump(20))/return secret()/' multi.atto >negative.atto
deny_import "${first[@]}" "${second[@]}"
grep -q unknown_name err
sed 's/pkg:internal/pkg:unknown/g' multi.atto >negative.atto
deny_import "${first[@]}" "${second[@]}"
grep -q 'absent from pinned' err
sed '/^import fnc bump/p' multi.atto >negative.atto
deny_import "${first[@]}" "${second[@]}"
grep -q "ambiguous or duplicate" err
sed '/^import fnc twice/d;s/twice(bump(20))/bump(41)/' multi.atto >negative.atto
deny_import "${first[@]}" "${second[@]}"
grep -q "unused package" err
cp multi.atto negative.atto
deny_import "${first[@]}" "${first[@]}"
grep -q 'duplicate package' err
deny_import "${first[@]}" "$other" internal/library.atto.h checked/library.o
grep -q 'pin mismatch' err

# Both pins use the same package leaf. Keep each provider's members scoped.
cat >modules.atto <<'SRC'
import module math from pkg '@org.project.math';
import module math as other from pkg:internal '@org.project.math';
pub fnc main(): int { return other.twice(math.bump(20)); }
SRC
"$CC_ATTO" --use-packages modules.atto modules "${first[@]}" "${second[@]}"
cc -Wl,-z,text modules/*.o -o scoped
result=0
./scoped || result=$?
test "$result" = 42
for change in 's/math.bump/bump/' 's/math.bump/other.bump/' 's/math.bump/math.private/' 's/math.bump(20)/math.bump()/' 's/ as other//' 's/module math from/module fake from/' 's/ as other/ as main/' 's/math.bump/math.inner.bump/'; do
    sed "$change" modules.atto >negative.atto
    deny_import "${first[@]}" "${second[@]}"
done

# Two declared modules share one package and export the same member.
core=@acme.compiler.core
echo 'define module front.lexer { pub fnc run(int x): int { return x+1; } }' >lexer.atto
echo 'define module back.parser { pub fnc run(int x): int { return x*2; } }' >parser.atto
lp=$("$CC_ATTO" --emit-library pkg "$core" lexer.atto lexer)
pp=$("$CC_ATTO" --emit-library pkg "$core" parser.atto parser)
rm lexer.atto parser.atto
leaves=("$lp" lexer/library.atto.h lexer/library.o "$pp" parser/library.atto.h parser/library.o)
cat >driver.atto <<'SRC'
define module api {
  import module front.lexer from pkg '@acme.compiler.core';
  import module back.parser as parse from pkg:zed '@acme.compiler.core';
  pub fnc compute(int x): int { return parse.run(lexer.run(x)); }
}
SRC
dp=$("$CC_ATTO" --emit-library pkg @acme.tools.driver driver.atto driver "${leaves[@]}")
rm driver.atto
driver=("$dp" driver/library.atto.h driver/library.o)
echo 'define module facade { import module api from pkg @acme.tools.driver; pub fnc answer(): int { return api.compute(20); } }' >wrapper.atto
wp=$("$CC_ATTO" --emit-library pkg @acme.tools.wrapper wrapper.atto wrapper "${driver[@]}" "${leaves[@]}")
rm wrapper.atto
wrapper=("$wp" wrapper/library.atto.h wrapper/library.o)
echo 'import module facade from pkg @acme.tools.wrapper; pub fnc main(): int { return facade.answer(); }' >consumer.atto
"$CC_ATTO" --use-packages consumer.atto final "${leaves[@]}" "${wrapper[@]}" "${driver[@]}"
cc -Wl,-z,text final/*.o -o chain
result=0
./chain || result=$?
test "$result" = 42
cp consumer.atto negative.atto
deny_import "${wrapper[@]}" "${driver[@]}"
grep -q 'missing transitive' err
sed 's/facade.answer()/api.compute(20)/' consumer.atto >negative.atto
deny_import "${wrapper[@]}" "${driver[@]}" "${leaves[@]}"
grep -q unknown_name err
sed 's/module facade/module wrapper/' consumer.atto >negative.atto
deny_import "${wrapper[@]}" "${driver[@]}" "${leaves[@]}"
grep -q 'absent from pinned' err

mkdir cache
cache_pair() {
    cp "$2/library.atto.h" "cache/$1.atto.h"
    cp "$2/library.o" "cache/$1.o"
}
cache_pair "$lp" lexer
cache_pair "$pp" parser
cache_pair "$dp" driver
cache_pair "$wp" wrapper
echo atto-native-lock-v1 >native.lock
printf '%s\n' "$lp" "$pp" "$dp" "$wp" | LC_ALL=C sort >>native.lock
"$CC_ATTO" --use-locked consumer.atto locked native.lock cache
cmp locked/app.o final/app.o
cc -Wl,-z,text locked/*.o -o offline
result=0
./offline || result=$?
test "$result" = 42
cp "cache/$lp.o" "cache/$pp.o"
if "$CC_ATTO" --use-locked consumer.atto rejected native.lock cache 2>err; then exit 1; fi
grep -q 'pin mismatch' err
echo '../invalid' >>native.lock
if "$CC_ATTO" --use-locked consumer.atto rejected native.lock cache 2>err; then exit 1; fi
grep -q 'invalid or unsorted' err
test ! -e rejected

# Zed Store::cached_artifact names both formats by archive digest.
cache_pair "$pp" parser
echo 'version = 1' >.zpkg.lock
zed_package() {
    local name=$1 package=$2 format=$3 digest
    shift 3
    if test "$format" = zip; then
        (cd cache && zip -q ../bundle.zip "$@")
        mv bundle.zip bundle
    else
        tar -czf bundle -C cache "$@"
    fi
    digest=$(sha256sum bundle | cut -d' ' -f1)
    cat >>.zpkg.lock <<LOCK
[[package]]
org = "acme"
name = "$name"
version = "1.0.0"
source = "https://registry.zpkg.net"
vcs_tag = "v1.0.0"
vcs_commit = "artifact-sha256:$digest"
format = "$format"
size = $(wc -c <bundle)
sha256 = "$digest"
LOCK
    cat >>bindings.toml <<MAP
[[binding]]
org = "acme"
name = "$name"
version = "1.0.0"
source = "https://registry.zpkg.net"
package = "$package"
MAP
    mv bundle "cache/$digest.tar.gz"
}
zed_package core "$core" tar.gz "$lp.atto.h" "$lp.o" "$pp.atto.h" "$pp.o"
zed_package driver @acme.tools.driver zip "$dp.atto.h" "$dp.o"
zed_package wrapper @acme.tools.wrapper tar.gz "$wp.atto.h" "$wp.o"
"$CC_ATTO" --use-zed-lock consumer.atto frozen .zpkg.lock bindings.toml .
cmp frozen/app.o final/app.o
cc -Wl,-z,text frozen/*.o -o zedapp
result=0
./zedapp || result=$?
test "$result" = 42
cat >frozen.toml <<'PLAN'
version = 1
entry = "consumer.atto"
[zed]
lock = ".zpkg.lock"
mapping = "bindings.toml"
home = "."
signed = false
PLAN
frozen_id=$("$CC_ATTO" --build-scalar frozen.toml built)
"$CC_ATTO" --build-scalar frozen.toml again built "$frozen_id" >/dev/null
grep -Fq '"action":"reused"' again/receipt.json
result=0
./again/program || result=$?
test "$result" = 42
sed 's/signed = false/signed = true/' frozen.toml >strict.toml
if "$CC_ATTO" --build-scalar strict.toml denied-strict built "$frozen_id" 2>err; then exit 1; fi
grep -q 'missing trusted Zed publisher' err
test ! -e denied-strict
deny_zed() {
    if "$CC_ATTO" --use-zed-lock consumer.atto rejected .zpkg.lock test.toml . 2>err; then exit 1; fi
    test ! -e rejected
    grep -q "$1" err
}
sed s/registry/other/ bindings.toml >test.toml
deny_zed 'registry mismatch'
sed s/1.0.0/1.0.1/ bindings.toml >test.toml
deny_zed 'version or registry'
sed s/compiler.core/compiler.fake/ bindings.toml >test.toml
deny_zed 'package mismatch'
cp bindings.toml test.toml
for file in cache/*.tar.gz; do printf 'X' | dd of="$file" conv=notrunc status=none; done
deny_zed 'archive integrity'
if "$CC_ATTO" --build-scalar frozen.toml denied-archive built "$frozen_id" 2>err; then exit 1; fi
grep -q 'archive integrity' err
test ! -e denied-archive

# Main's mutable-local lowering must preserve imported calls and SSA reads.
sed 's/return other.twice(math.bump(20));/const start = 19; let x = start; x += 1; return other.twice(math.bump(x));/' modules.atto >mutable.atto
"$CC_ATTO" --use-packages mutable.atto mutable "${first[@]}" "${second[@]}"
cc -Wl,-z,text mutable/*.o -o mutable-app
result=0
./mutable-app || result=$?
test "$result" = 42

"$CC_ATTO" --describe-header v1/library.atto.h >description
grep -Fq '"parameters":["checked-i64-by-value"]' description
grep -Fq '"execution":"synchronous"' description
compare() { "$CC_ATTO" --compare-headers "$1" "$2" >diff.json; }
compare v1/library.atto.h v2/library.atto.h
grep -Fq '"semantic_changes":[]' diff.json
grep -Fq '"linkage_changes":[]' diff.json
compare v1/library.atto.h extra/library.atto.h
grep -Fq '"added":["other"]' diff.json
grep -Fq '"linkage_changes":[]' diff.json
compare extra/library.atto.h bad/library.atto.h
grep -Fq '"removed":["other"]' diff.json
grep -Fq '"semantic_changes":["bump"]' diff.json
grep -Fq '"linkage_changes":["bump"]' diff.json
compare legacy.h v1/library.atto.h
grep -Fq '"semantic_changes":[]' diff.json
grep -Fq '"linkage_changes":["bump"]' diff.json
if compare lexer/library.atto.h parser/library.atto.h 2>err; then exit 1; fi
grep -q 'different scalar module identities' err
sed 's/:sync:/:suspends:/' v1/library.atto.h >unsupported.h
if "$CC_ATTO" --describe-header unsupported.h >report 2>err; then exit 1; fi
test ! -s report
