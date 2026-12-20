import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {nativeBinInventory,checkMutations} from './native-cargo-bin-inventory.mjs';
const manifest=readFileSync(new URL('../native/Cargo.toml',import.meta.url),'utf8');
test('native package keeps all three existing explicit targets',()=>assert.deepEqual(nativeBinInventory(manifest),[["atto_telemetry_ids","src/bin/atto_telemetry_ids.rs"],["ci_verify","src/bin/ci_verify.rs"],["oresc","src/main.rs"]]));
test('native target drift, implicit admission and duplicates are denied',()=>assert.equal(checkMutations(manifest,nativeBinInventory),8));
