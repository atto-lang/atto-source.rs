#!/usr/bin/env bash
set -euo pipefail
compiler=$(realpath "$1")
fixture=$(realpath "$2")
test "$(git -C "$fixture" rev-parse HEAD)" = 43250b398f0d33678d97f950c681a654aa8ff15f
test "$(git -C "$fixture" rev-parse HEAD^{tree})" = 5bef8341fdd59b7c2fbf155a59d35b50aa3c72c4
test "$(git hash-object "$fixture/v3/nested.atto")" = ee67b17113c300bbf88a9e9951ebc2d1b050357b
test "$(git hash-object "$fixture/v3/check_wasm.mjs")" = bf35d54310f5a05f0e175fb7ebc5197c2c6d66a2
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
"$compiler" --typed-overflow-recovery-v1 "$fixture/v3/nested.atto" -o nested.wasm
"$compiler" --typed-overflow-recovery-v1 "$fixture/v3/nested.atto" -o repeat.wasm
cmp nested.wasm repeat.wasm
node "$fixture/v3/check_wasm.mjs" nested.wasm | tee result
grep -Fx 'NESTED_WASM_PASS calls=85683 inner_ok=38811,8034,3243,105 inner_caught=27720,5460,2310,0' result
cat > check.mjs <<'EOF'
import assert from 'node:assert/strict';
import fs from 'node:fs';
const m=new WebAssembly.Module(fs.readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(m),[]);
const {exports:e}=new WebAssembly.Instance(m);
const p=e.__heap_base.value, mem=new DataView(e.memory.buffer);
assert.equal(mem.byteLength,65536);
assert.throws(()=>e.memory.grow(1),RangeError);
for(const prior of [-(1n<<63n),73n,(1n<<63n)-1n]){
    mem.setBigInt64(p,prior,true);
    const rc=e.oreslang_scalar_entry(0n,0n,0n,0n,p);
    assert.equal(rc,process.argv[3]==='ok'?0:2);
    assert.equal(mem.getBigInt64(p,true),rc===0?BigInt(process.argv[4]):prior);
}
EOF
count=0
while IFS=$'\t' read -r label category expected; do
    if [ "$label" = case ]; then continue; fi
    "$compiler" --typed-overflow-recovery-v1 "$fixture/v3/$label.atto" -o "$label.wasm"
    node check.mjs "$label.wasm" "$category" "$expected"
    echo "RUST_CLOSED_NESTED_PASS $label $category calls=3"
    count=$((count+1))
done < "$fixture/v3/expected.tsv"
test "$count" -eq 10
handler='}catch(err){if err is type ArithmeticOverflowError{return 73;}else{throw err;}}finally{} }'
printf 'pub fnc main(int a,int b,int c,int d,int e):int{try{return a;%s\n' "$handler" > bad-arity.atto
printf 'pub fnc main():int{try{return true;%s\n' "$handler" > bad-type.atto
printf 'pub fnc main():int{try{return main();%s\n' "$handler" > bad-recursive.atto
printf 'pub fnc main():int{try{return 9223372036854775808;%s\n' "$handler" > bad-range.atto
printf '%s\n' 'pub fnc main():int{try{return 1;}catch(e){if x is type ArithmeticOverflowError{return 73;}else{throw err;}}finally{}}' > bad-binding.atto
printf '%s\n' 'pub fnc main():int{try{return 1;}catch(e){if e is type Error{return 73;}else{throw err;}}finally{}}' > bad-category.atto
printf '%s\n' 'pub fnc main():int{try{return 1;}catch(e){if e is type ArithmeticOverflowError{return 73;}else{throw e;}}finally{return 0;}}' > bad-cleanup.atto
printf 'pub fnc main():int{try{return missing(1);%s\n' "$handler" > bad-callee.atto
printf 'pub fnc main():int{try{return 1;%s trailing\n' "$handler" > bad-trailing.atto
printf '%s\n' 'pub fnc main():int{try{return Integer.div_trunc(1, 0);}catch(e){if e is type ArithmeticOverflowError{return 73;}else{return 99;}fi}finally{}}' > bad-unmatched-return.atto
printf '%s\n' 'pub fnc main():int{try{return Integer.div_trunc(1, 0);}catch(e){if e is type ArithmeticOverflowError{return 73;}else{throw other;}}finally{}}' > bad-rethrow-binding.atto
for source in bad-*.atto; do
    status=0
    "$compiler" --typed-overflow-recovery-v1 "$source" -o denied.wasm > out 2> err || status=$?
    test "$status" -eq 1
    test ! -e denied.wasm
    grep -F E_TYPED_OVERFLOW_V1 err
    echo "RUST_RECOVERY_NEGATIVE_PASS $source"
done
# Additional arithmetic and ABI controls: subtract, negate, slot order,
# and failure before the next operand. No native arithmetic oracle shortcuts.
printf 'pub fnc main(a:int,b:int):int{try{return a-b;%s\n' "$handler" > subtract.atto
printf 'pub fnc main(a:int):int{try{return -a;%s\n' "$handler" > negate.atto
printf 'pub fnc main(a:int,b:int,c:int,d:int):int{try{return ((a*100+b)*100+c)*100+d;%s\n' "$handler" > slots.atto
for mode in subtract negate slots; do
    "$compiler" --typed-overflow-recovery-v1 "$mode.atto" -o "$mode.wasm"
done
node --input-type=module <<'EOF'
import assert from 'node:assert/strict';
import fs from 'node:fs';
const lo=-(1n<<63n),hi=(1n<<63n)-1n;
const edge=[lo,lo+1n,-2n,-1n,0n,1n,2n,hi-1n,hi];
let count=0;
for(const mode of ['subtract','negate','slots']){
    const m=new WebAssembly.Module(fs.readFileSync(mode+'.wasm'));
    assert.deepEqual(WebAssembly.Module.imports(m),[]);
    const {exports:e}=new WebAssembly.Instance(m);
    const p=e.__heap_base.value, mem=new DataView(e.memory.buffer);
    function call(a,b,c,d,want){
        mem.setBigInt64(p,17n,true);
        assert.equal(e.oreslang_scalar_entry(a,b,c,d,p),0);
        assert.equal(mem.getBigInt64(p,true),want);count++;
    }
    if(mode==='subtract')for(const a of edge)for(const b of edge){
        const r=a-b;call(a,b,0n,0n,r<lo||r>hi?73n:r);
    }
    if(mode==='negate')for(const a of edge)call(a,0n,0n,0n,a===lo?73n:-a);
    if(mode==='slots'){call(1n,2n,3n,4n,1020304n);call(4n,3n,2n,1n,4030201n);}
}
assert.equal(count,92);
console.log('RUST_RECOVERY_EXTRA_PASS calls=92');
EOF
echo 'RUST_NESTED_RECOVERY_PASS dynamic=85683 closed=30 extra=92 invalid=11'
