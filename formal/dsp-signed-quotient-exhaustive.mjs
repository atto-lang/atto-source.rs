// Exhaustive finite-domain signed quotient parity oracle.
// Run: node formal/dsp-signed-quotient-exhaustive.mjs
function checkSignedMean() {
  // Abstract signed-i16, 1..3 sample moving average; not compiler/runtime execution.
  let cases = 0, floorDisagreements = 0, unsignedDisagreements = 0;
  const byDivisor = [];
  const minI64 = -(1n << 63n), maxI64 = (1n << 63n) - 1n;
  function require(ok, msg) { if (!ok) throw Error(msg); }
  for (let n = 1; n <= 3; n++) {
    let count = 0, floorCount = 0;
    for (let sum = -32768 * n; sum <= 32767 * n; sum++) {
      // JS Number path is exact throughout this bounded domain; BigInt is independent signed oracle.
      const q = Math.trunc(sum / n);
      const s = BigInt(sum), d = BigInt(n), expected = s / d;
      const remainder = s - BigInt(q) * d;
      require(BigInt(q) === expected, "signed quotient mismatch");
      require(q >= -32768 && q <= 32767, "result outside i16");
      require(remainder > -d && remainder < d, "invalid remainder magnitude");
      require(remainder === 0n || (remainder > 0n) === (s > 0n), "invalid remainder sign");
      require(s >= minI64 && s <= maxI64 && -s >= minI64 && -s <= maxI64, "i64 range");
      // Construct an actual sample tuple for every sum class, rather than assuming reachability.
      let remaining = sum;
      for (let slots = n; slots > 0; slots--) {
        const sample = Math.max(-32768, remaining - 32767 * (slots - 1));
        require(sample >= -32768 && sample <= 32767, "invalid reachability witness");
        remaining -= sample;
      }
      require(remaining === 0, "unreachable sum class");
      if (Math.floor(sum / n) !== q) { floorCount++; floorDisagreements++; }
      if (BigInt.asUintN(64, s) / d !== expected) unsignedDisagreements++;
      cases++; count++;
    }
    byDivisor.push({ divisor:n, cases:count, floorDisagreements:floorCount });
  }
  require(cases === 393213, "coverage count");
  require(floorDisagreements === 98304, "floor mutant escaped");
  require(unsignedDisagreements > 0, "unsigned mutant escaped");
  return {cases, floorDisagreements, unsignedDisagreements, byDivisor, scope:"abstract arithmetic only; no compiled guest"};
}
console.log(JSON.stringify(checkSignedMean()));
