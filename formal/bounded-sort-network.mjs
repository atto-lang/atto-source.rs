// Fixed schedule matching bounded scalar sequence sort. Reference only.
// Zero-one principle requires the independent threshold SMT lemma.
import assert from 'node:assert/strict';
let cases = 0, comparisons = 0, mutant = 0;
function execute(cells, descending, skipLast = false) {
  const n = cells.length;
  for (let pass = 1; pass < n; pass++) {
    for (let j = 0; j < n - pass; j++) {
      if (skipLast && pass === n - 1 && j === 0) continue;
      comparisons += Number(!skipLast);
      if (descending ? cells[j] < cells[j + 1] : cells[j] > cells[j + 1]) {
        const left = cells[j]; cells[j] = cells[j + 1]; cells[j + 1] = left;
      }
    }
  }
  return cells;
}
for (let n = 1; n <= 16; n++) {
  for (let mask = 0; mask < 2 ** n; mask++) {
    const input = Array.from({length:n}, (_, i) => (mask >>> i) & 1);
    const ones = input.reduce((a,b) => a+b, 0);
    for (const descending of [false,true]) {
      const expected = Array.from({length:n}, (_, i) => Number(descending ? i < ones : i >= n - ones));
      assert.deepEqual(execute(input.slice(), descending), expected);
      cases++;
      if (execute(input.slice(), descending, true).some((v,i) => v !== expected[i])) mutant++;
    }
  }
}
assert.equal(cases, 262140);
assert.ok(mutant > 0, 'missing comparison mutant must be detected');
console.log(`SORT_NETWORK_REFERENCE cases=${cases} comparisons=${comparisons} mutant_failures=${mutant}`);
