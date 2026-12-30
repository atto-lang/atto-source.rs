#!/usr/bin/env bash
# Run the nine otherwise ignored tests in the static import workflow offline.
# Pass the atto-common-source and atto-platform-conformance repositories.
# Their working trees are never used. Only the named pinned blobs are copied.
set -euo pipefail
common=$(realpath "${1:?expected atto-common-source checkout}")
parity=$(realpath "${2:?expected atto-platform-conformance checkout}")
cd "$(dirname "$0")/.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT

extract() {
    local repo=$1 revision=$2 path=$3 blob=$4
    mkdir -p "$temp/$(dirname "$path")"
    git -C "$repo" show "$revision:$path" > "$temp/$path"
    test "$(git hash-object "$temp/$path")" = "$blob"
}
frame=e0874e8d7f2fa08226237d50540f2a40e26942a1
extract "$common" "$frame" tests/closure_frame_cross_language.cpp 64b32da4c6602dbd8f22ff52bcaa0e95ed765ccf
extract "$common" "$frame" reference/closure_frame_certificate_producer.hpp b05fe9e66da5411a9f481ab78971f88f511aa1b1
extract "$common" "$frame" reference/closure_frame_planner.hpp 148c34bdfa5ce6cc025ae183043e2be472d54ce1
extract "$common" "$frame" reference/closure_frame_pair_certificate.hpp ed65f54fa6da079b55c682170b3efea1bdee2f33
export ATTO_FRAME_NATIVE="$temp/native"
g++ -std=c++20 -O2 -Wall -Wextra -Werror "$temp/tests/closure_frame_cross_language.cpp" -o "$ATTO_FRAME_NATIVE"

extract "$parity" e5160dbfa6d2d38382589507e5392f5e14a38084 scripts/generate-actor-scalar-signature-pairs.mjs 99da4f8c9860beffb7f57ce7dd3b1e1e97744c5a
node "$temp/scripts/generate-actor-scalar-signature-pairs.mjs" > "$temp/pairs.jsonl"
export ATTO_ACTOR_SIGNATURE_FRAMES="$temp/frames"
node - "$temp/pairs.jsonl" > "$ATTO_ACTOR_SIGNATURE_FRAMES" <<'JS'
const data = require('node:fs').readFileSync(process.argv[2]);
const digest = require('node:crypto').createHash('sha256').update(data).digest('hex');
if (digest !== 'bfb3a90c4e369f08d800390c26a42971cb83fc338d8801d02418e86452237b66')
    throw Error('actor signature corpus mismatch');
for (const row of data.toString().trimEnd().split('\n')) {
    const {id, expect, sourceUnits} = JSON.parse(row);
    const units = ['actor','contract','method'].map(n => sourceUnits['src/' + n + '.atto']);
    process.stdout.write([id, expect, ...units.map(s => Buffer.byteLength(s))].join(' ') + '\n' + units.join(''));
}
JS
cargo test --offline --locked --no-fail-fast \
    --test actor_scalar_signature_shared --test callable_metadata_closed_guest_v1 \
    --test typed_checked_trap_frame --test typed_checked_trap_matrix \
    --test typed_scalar_frame_cfg --test typed_scalar_frame_cfg_matrix \
    --test typed_scalar_frame_events --test typed_scalar_loop_frame \
    --test typed_scalar_loop_frame_matrix -- --ignored --nocapture
