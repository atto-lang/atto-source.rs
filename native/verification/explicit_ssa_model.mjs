// Bounded SSA semantic model; not production parser/compiler execution.
function run() {
  const ops = ["+", "-", "*"], secondOps = [...ops, "="];
  const math = (op, x, y) => op === "+" ? x + y : op === "-" ? x - y : x * y;
  const oracle = (op, x, y) => {
    const z = math(op, x, y);
    return z >= -8 && z <= 7 ? z : null;
  };
  const checked = (op, x, y) => {
    const raw = math(op, x, y), narrow = ((raw + 8) & 15) - 8;
    return narrow === raw ? narrow : null;
  };
  let cases = 0, success = 0, failed = 0, stale = 0, skipped = 0, premature = 0;
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  for (let a = -8; a <= 7; a++) for (let b = -8; b <= 7; b++) for (let c = -8; c <= 7; c++) {
    for (const op1 of ops) for (const op2 of secondOps) {
      const prior = 42;
      let x = a, out = prior, status = 0;
      const old = x;
      const first = oracle(op1, x, b);
      if (first === null) status = 1;
      else {
        x = first;
        const last = op2 === "=" ? c : oracle(op2, x, c);
        if (last === null) status = 1;
        else { x = last; out = [old, x]; }
      }
      const expected = [status, out];
      const slots = [a];
      const v1 = checked(op1, slots[0], b);
      let actual = [1, prior];
      if (v1 !== null) {
        slots.push(v1);
        const v2 = op2 === "=" ? c : checked(op2, slots[1], c);
        if (v2 !== null) { slots.push(v2); actual = [0, [slots[0], slots[2]]]; }
      }
      if (!same(expected, actual)) throw new Error("SSA mismatch");
      if (status) failed++; else success++;
      if (v1 !== null && op2 !== "=") {
        const v = checked(op2, slots[0], c);
        if (!same(expected, v === null ? [1,prior] : [0,[a,v]])) stale++;
      }
      if (op2 === "=" && !same(expected, [0,[a,c]])) skipped++;
      if (v1 !== null && status && !same(expected, [1,[a,v1]])) premature++;
      cases++;
    }
  }
  if (cases !== 49152 || success + failed !== cases || !stale || !skipped || !premature) throw new Error("coverage");
  const result = {cases,success,failed,stale,skipped,premature};
  return result;
}
console.log('EXPLICIT_SSA_MODEL_PASS '+JSON.stringify(run()));
