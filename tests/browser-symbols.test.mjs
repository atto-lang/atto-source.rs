import {test} from 'node:test';
import assert from 'node:assert/strict';
import {matchingNames} from '../scripts/browser-symbols.mjs';

// One import-free function returning i32.const 42, plus optional function names.
const release = Buffer.from('0061736d010000000105016000017f030201000a06010400412a0b','hex');
const name = Buffer.from('000d046e616d650106010003666f6f','hex');
const named = Buffer.concat([release, name]);

test('a diagnostic copy can label the release without changing its code', () => {
  assert.equal(matchingNames(release, named, 1).get(0), 'foo');
});
test('reject code drift even when the indexed function has the same length', () => {
  const changed = Buffer.from(named);
  changed[release.length - 2] = 43;
  assert.throws(() => matchingNames(release, changed, 1), /sections differ/);
});
test('reject missing, duplicate, malformed and out-of-range names', () => {
  assert.throws(() => matchingNames(release, release, 1), /one Wasm name/);
  assert.throws(() => matchingNames(release, Buffer.concat([named, name]), 1));
  const corrupt = Buffer.from(named);
  corrupt[corrupt.length - 4] = 9;
  assert.throws(() => matchingNames(release, corrupt, 1), /truncated/);
  assert.throws(() => matchingNames(release, named, 0), /index/);
});
