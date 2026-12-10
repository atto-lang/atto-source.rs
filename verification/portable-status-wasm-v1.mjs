// Production CLI -> Wasm -> Node guest execution; independent BigInt oracle.
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";

const cli = resolve(process.argv[2] || "target/debug/attoc");
const fixture = readFileSync(new URL("./foreign-source/portable-checked-scalar-v1.tsv", import.meta.url), "utf8");
const lines = fixture.trimEnd().split("\n");
assert.deepEqual(lines.slice(0, 3), [
  "# atto.portable-checked-scalar.v1",
  "# source JSON git blob: 2cf341a159d9873ab48d032b6954038256b5ed90",
  "id\texpression\tstatus\tvalue",
]);
const dir = mkdtempSync(join(tmpdir(), "atto-status-"));
const source = join(dir, "guest.atto");
let serial = 0;
const crossEngine = process.env.ATTO_WASMTIME_PYTHON;
const modules = new Map();
function observe(guest, args, expected, label) {
  const actual = guest.invoke(...args);
  assert.deepEqual(actual, expected, label);
  if (crossEngine) {
    if (!modules.has(guest.output)) modules.set(guest.output, {
      file: guest.output, source: guest.source, sha256: createHash('sha256').update(guest.bytes).digest('hex'), cases: [],
    });
    modules.get(guest.output).cases.push({ args: args.map(String), expected: [expected[0], String(expected[1])] });
  }
  return actual;
}
function compile(text, reject = false) {
  writeFileSync(source, text);
  const output = join(dir, "guest-" + serial++ + ".wasm");
  const result = spawnSync(cli, ["--portable-checked-status-v1", source, "-o", output], {
    encoding: "utf8", timeout: 30000,
  });
  assert.ifError(result.error);
  if (reject) {
    assert.equal(result.status, 1, result.stderr);
    assert.equal(existsSync(output), false);
    return;
  }
  assert.equal(result.status, 0, result.stderr);
  const bytes = readFileSync(output);
  assert.equal(WebAssembly.validate(bytes), true);
  const module = new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  assert.deepEqual(WebAssembly.Module.exports(module), [
    { name: "atto_portable_status_v1", kind: "function" },
  ]);
  // This profile must not declare even a private memory/table/global.
  const sections = [];
  let offset = 8;
  while (offset < bytes.length) {
    sections.push(bytes[offset++]);
    let n = 0, shift = 0, byte;
    do {
      byte = bytes[offset++];
      n += (byte & 127) * 2 ** shift;
      shift += 7;
      assert.ok(shift <= 35);
    } while (byte & 128);
    offset += n;
  }
  assert.equal(offset, bytes.length);
  assert.deepEqual(sections, [1, 3, 7, 10]);
  return { bytes, output, source: text, invoke: new WebAssembly.Instance(module).exports.atto_portable_status_v1 };
}
const LO = -(1n << 63n), HI = (1n << 63n) - 1n;
const check = (v) => v < LO || v > HI ? [1, 0n] : [0, v];
const bin = (op, a, b) => {
  if (a[0]) return a;
  if (b[0]) return b;
  const x = a[1], y = b[1];
  if (op === "/" && y === 0n) return [2, 0n];
  return check(op === "+" ? x + y : op === "-" ? x - y : op === "*" ? x * y : x / y);
};
const ok = (x) => [0, x];
const dynamic = (e) => "pub fnc main(int a, int b): int { return " + e + "; }";
const closed = (e) => "pub fnc main(): int { return " + e + "; }";
try {
  let canonical = 0, dynamicCount = 0;
  for (const [i, row] of lines.slice(3).entries()) {
    const [id, expression, status, value, ...extra] = row.split("\t");
    assert.equal(extra.length, 0);
    assert.equal(id, "scalar-" + String(i + 1).padStart(2, "0"));
    const expected = [Number(status), value === "-" ? 0n : BigInt(value)];
    const a = compile(closed(expression)), b = compile(closed(expression));
    assert.deepEqual(a.bytes, b.bytes, id + " deterministic bytes");
    for (const prior of [0n, LO, HI]) {
      const actual = observe(a, [], expected, id);
      const committed = actual[0] === 0 ? actual[1] : prior;
      assert.equal(committed, expected[0] === 0 ? expected[1] : prior);
      canonical++;
    }
  }
  const values = [LO, LO+1n, -4294967296n, -65536n, -42n, -1n, 0n, 1n, 42n, 65536n, 4294967296n, HI-1n, HI];
  for (const [expr, oracle] of [
    ...["+", "-", "*", "/"].map(op => ["a" + op + "b", (a,b) => bin(op, ok(a), ok(b))]),
    ["(a/b)+(b/a)", (a,b) => bin("+", bin("/",ok(a),ok(b)), bin("/",ok(b),ok(a)))],
    ["(a+1)/(b-b)", (a,b) => bin("/",bin("+",ok(a),ok(1n)),bin("-",ok(b),ok(b)))],
    ["(a/(b-b))+(a+1)", (a,b) => bin("+",bin("/",ok(a),bin("-",ok(b),ok(b))),bin("+",ok(a),ok(1n)))],
  ]) {
    const guest = compile(dynamic(expr));
    for (const a of values) for (const b of values) {
      observe(guest, [a,b], oracle(a,b), expr + " " + a + " " + b);
      dynamicCount++;
    }
  }
  const neg = compile(dynamic("-a"));
  for (const a of values) {
    observe(neg, [a,0n], check(-a), 'negation');
    dynamicCount++;
  }
  const invalid = [
    closed("a"), closed("1/0+ab"), closed("1//0"), closed("1/*2*/"),
    closed("a(1)"), closed("1+true"), closed("1; return 2"),
    closed("9223372036854775808"), closed("1+" + "(".repeat(40) + "1" + ")".repeat(40)),
    "pub fnc main(int a): int { return a; }", "pub fnc main(): bool { return true; }",
  ];
  for (const bad of invalid) compile(bad, true);
  assert.equal(canonical, 48);
  assert.equal(dynamicCount, 1196);
  if (crossEngine) {
    const manifest = join(dir, "wasmtime-observations.json");
    writeFileSync(manifest, JSON.stringify([...modules.values()]));
    const runner = fileURLToPath(new URL("./portable-status-wasmtime-v1.py", import.meta.url));
    const replay = spawnSync(crossEngine, [runner, manifest], { encoding: "utf8", timeout: 120000 });
    assert.ifError(replay.error);
    assert.equal(replay.status, 0, replay.stderr);
    assert.ok(replay.stdout.split("\n").includes("RUST_PORTABLE_STATUS_WASMTIME_PASS modules=24 observations=1244"));
    process.stdout.write(replay.stdout);
  }
  console.log("RUST_PORTABLE_STATUS_WASM_PASS canonical=48 dynamic=1196 negatives=11");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
