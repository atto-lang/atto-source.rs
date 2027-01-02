#!/usr/bin/env bash
# The only input carried between generations by the driver is the trusted digest.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
cat >plan.toml <<'PLAN'
version = 1
entry = "app.atto"
[[library]]
package = "@acme.compiler.core"
source = "math.atto"
[[library]]
provider = "internal"
package = "@acme.compiler.core"
source = "other.atto"
[[library]]
package = "@acme.runtime.driver"
source = "wrapper.atto"
PLAN
echo 'define module api.math { pub fnc increment(int x): int { return x+1; } pub fnc unused(): int { return 9; } }' >math.atto
echo 'define module api.math { pub fnc increment(int x): int { return x+1; } }' >other.atto
cat >wrapper.atto <<'SRC'
define module wrapper {
  import module api.math as a from pkg '@acme.compiler.core';
  import module api.math as b from pkg:internal '@acme.compiler.core';
  pub fnc compute(int x): int { return b.increment(a.increment(x)); }
}
SRC
echo "import module wrapper as w from pkg:zed '@acme.runtime.driver'; pub fnc main(): int { return w.compute(40); }" >app.atto
build() { "$CC_ATTO" --build-scalar plan.toml "$@"; }
expect() {
    local status=0
    "$1/program" || status=$?
    test "$status" = "$2"
}
reject() {
    if build denied "$@" >out 2>err; then exit 1; fi
    test ! -s out
    test ! -e denied
}
old=$(build old)
test "$old" = "$(sha256sum old/receipt.json | cut -d' ' -f1)"
expect old 42
sed -i 's/x+1/x+2/;s/unused()/unused(int y)/' math.atto
new=$(build new old "$old")
expect new 43
cmp old/app.o new/app.o
test "$(grep -o '"action":"reused"' new/receipt.json |wc -l)" = 3
# Clean and incremental builds agree even about native objects.
build clean >/dev/null
for file in new/*.o; do cmp "$file" "clean/${file##*/}"; done
expect clean 43
cmp clean/program new/program
# Wrong digest, stale object and broken source must never publish a receipt.
reject old "$new"
grep -q 'receipt digest mismatch' err
printf X >>new/app.o
reject new "$new"
grep -q 'cached object mismatch' err
sed -i 's/increment(int x)/increment()/;s/x+2/42/' math.atto
reject old "$old"
grep -q call_arity err
sed -i 's/a.increment(x)/a.increment()/' wrapper.atto
build fixed old "$old" >/dev/null
expect fixed 43
test "$(grep -o '"action":"reused"' fixed/receipt.json |wc -l)" = 2
expect old 42
# A source-free successful link must be followed by a successful recheck.
sed -i 's/pkg:zed/pkg:unknown/' app.atto
reject old "$old"
grep -q 'absent from pinned' err

# The application can be rebuilt in a fresh directory with zero library
# sources and no prior receipt, using only pinned v4 contracts and objects.
sed -i 's/pkg:unknown/pkg/' app.atto
rm math.atto other.atto wrapper.atto
printf 'version = 1\nentry = "app.atto"\n' >plan.toml
for file in old/*.contract.json; do
    pin=${file##*/}
    pin=${pin%.contract.json}
    printf '[[binary]]\npin = "%s"\ncontract = "%s"\nobject = "old/dep-%s.o"\n' "$pin" "$file" "$pin" >>plan.toml
done
build binary >/dev/null
expect binary 42
cmp binary/app.o old/app.o
sed -i 's/"synchronous"/"suspends"/' "$file"
reject
grep -q 'incompatible compiled contract' err

# Ship a standalone provider and a library built against its binary contract.
echo 'define module leaf { pub fnc v(): int { return 40; } }' >leaf.atto
leaf=$("$CC_ATTO" --emit-library-v4 pkg @demo.base.leaf leaf.atto leaf)
rm leaf.atto
echo "define module api { import module leaf from pkg:zed '@demo.base.leaf'; pub fnc answer(): int { return leaf.v()+2; } }" >api.atto
api=$("$CC_ATTO" --emit-library-v4 pkg @demo.base.api api.atto api "$leaf" leaf/library.contract.json leaf/library.o)
rm api.atto
echo "import module api from pkg '@demo.base.api'; pub fnc main(): int { return api.answer(); }" >app.atto
cat >plan.toml <<PLAN
version = 1
entry = "app.atto"
[[binary]]
pin = "$api"
contract = "api/library.contract.json"
object = "api/library.o"
[[binary]]
pin = "$leaf"
contract = "leaf/library.contract.json"
object = "leaf/library.o"
PLAN
build standalone >/dev/null
expect standalone 42
printf X >>leaf/library.o
reject
grep -q 'invalid or duplicate external module' err
