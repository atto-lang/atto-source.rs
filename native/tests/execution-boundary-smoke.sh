#!/bin/sh
# Linux host smoke for the scalar AOT object path. No guest actor ABI implied.
set -eu
compiler=${1:?supply the native oresc executable}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
printf '%s\n' 'pub fnc main(): int { return helper(); } fnc helper(): int { return 42; }' > "$tmp/good.atto"
for mode in dev release strict-aot; do
    set --
    if [ "$mode" != dev ]; then set -- "--$mode"; fi
    "$compiler" "$@" "$tmp/good.atto" "$tmp/$mode.o"
    cc "$tmp/$mode.o" -o "$tmp/$mode"
    result=0
    "$tmp/$mode" || result=$?
    test "$result" -eq 42
    echo "$mode returned $result"
done
for body in 'import Thread from std.thread; pub fnc main(): int { return 0; }' \
    'pub fnc main(): int { return helper(); } fnc helper(): int { return missing(); }'; do
    printf '%s\n' "$body" > "$tmp/bad.atto"
    if "$compiler" "$tmp/bad.atto" "$tmp/bad.o"; then exit 1; fi
    test ! -e "$tmp/bad.o"
done
echo "Rejected unsupported source before object publication"
