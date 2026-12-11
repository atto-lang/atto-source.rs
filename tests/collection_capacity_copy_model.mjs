import assert from 'node:assert/strict';
// Abstract layout arithmetic only; not execution of the Rust storage kernel.
const layouts = ['aos', 'soa', 1, 2, 4, 8, 16];
function words(layout, fields, capacity) {
  return fields * (typeof layout === 'number' ? Math.ceil(capacity / layout) * layout : capacity);
}
function index(layout, fields, capacity, row, field) {
  if (layout === 'aos') return row * fields + field;
  if (layout === 'soa') return field * capacity + row;
  return Math.floor(row / layout) * fields * layout + field * layout + row % layout;
}
let shapes = 0, short = 0, prefix = 0, cells = 0;
for (const layout of layouts) for (let fields = 1; fields <= 8; fields++) {
  for (let capacity = 0; capacity <= 32; capacity++) {
    for (let initialized = 0; initialized <= capacity; initialized++) {
      const source = new Array(words(layout, fields, capacity)).fill(0);
      const target = new Array(words(layout, fields, capacity)).fill(0);
      const touched = new Set();
      for (let row = 0; row < initialized; row++) for (let field = 0; field < fields; field++) {
        const i = index(layout, fields, capacity, row, field);
        assert.ok(i >= 0 && i < source.length && !touched.has(i));
        touched.add(i); source[i] = row * fields + field + 1; cells++;
      }
      assert.equal(target.length, source.length);
      for (let i = 0; i < source.length; i++) target[i] = source[i];
      assert.deepEqual(target, source);
      if (initialized < capacity) for (let field = 0; field < fields; field++) {
        assert.equal(target[index(layout, fields, capacity, initialized, field)], 0); prefix++;
      }
      if (words(layout, fields, initialized) !== source.length) short++;
      shapes++;
    }
  }
}
assert.ok(short > 0);
console.log(JSON.stringify({shapes, shortAllocationCounterexamples:short, nextRowZeroChecks:prefix, activeCellChecks:cells}));
