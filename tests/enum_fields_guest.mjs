// Enums whose variants have fields (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md,
// 2027-01-01-enums-own-their-fields.md). Every field is a value here, so the enum is one too.
// ATTOC=target/debug/attoc node tests/enum_fields_guest.mjs
import assert from 'node:assert/strict';
import {mkdtempSync, writeFileSync, readFileSync, rmSync, existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const compiler = process.env.ATTOC;
assert.ok(compiler, 'set ATTOC to the compiler');
const dir = mkdtempSync(join(tmpdir(), 'enum-fields-'));

const LEVEL = 'define enum Level { Low, High { by: int, note: String } }\n';
const SHAPE = `define enum Shape { Dot, Circle { float r }, Box { w: int, h: int, filled: bool, } }
fnc area(Shape s): int {
  return match s over on Dot -> 0, on Circle { r } -> r > 1.5 ? 10 : 1, on Box { h, w } -> w * h end;
}
`;
const INNER = `define enum Color as Red Green end
define enum Paint { Clear, Flat { color: Color }, Mixed { level: Level, color: Color } }
`;
const main = body => `pub fnc main(): int { ${body} }`;

const RUNS = [
  // Build, match, and fields in any order.
  [LEVEL + main('val x = Level.High { by: 4, note: "abc" }; return match x over on Level.Low -> 0, on Level.High { note, by } -> by * 10 + (note eq "abc" ? 3 : 0) end;'), 43],
  [LEVEL + main('val x = Level.Low; return match x over on Level.Low -> 7, on Level.High { by } -> by end;'), 7],
  [LEVEL + main('let Level x = Level.Low; set x <- Level.High { note: "q", by: 2 }; let int r = 0; do match x over on Low -> { set r <- 1; } on High { by } -> { set r <- by; } end return r;'), 2],
  [SHAPE + main('return area(Shape.Dot) + area(Shape.Circle { r: 2 }) + area(Shape.Circle { r: 1.0 }) * 100 + area(Shape.Box { filled: true, h: 3, w: 7 }) * 1000;'), 21110],
  // An arm that names no fields, a guard, and a catch-all.
  [LEVEL + main('val x = Level.High { by: 4, note: "" }; return match x over on High { by } when by > 5 -> 1, on High -> 2, on _ -> 3 end;'), 2],
  [LEVEL + main('val x = Level.High { by: 9, note: "" }; return match x over on High { by } when by > 5 -> by, on other -> 2 end;'), 9],
  // The value is a copy: a later `set` does not change it.
  [LEVEL + main('let Level a = Level.High { by: 1, note: "" }; val b = a; set a <- Level.Low; return match b over on High { by } -> by, on Low -> 0 end;'), 1],
  // Parameters, results, recursion and loops.
  [LEVEL + `fnc next(Level x): Level { return match x over on Low -> Level.High { by: 1, note: "n" }, on High { by, note } -> Level.High { by: by * 2, note: note + "n" } end; }
   ` + main('let Level x = Level.Low; for (let int i = 0; i < 5; i++) { set x <- next(x); } return match x over on Low -> 0, on High { by, note } -> by + (note eq "nnnnn" ? 5 : 0) end;'), 21],
  // Values are evaluated from left to right, as written.
  [`define enum P { Two { a: int, b: int } }
   define class C as pub let int n = 0; pub next(mut self)(): int { set self.n <- self.n * 10 + 1; return self.n; } end
   ` + main('let c = new C(); val p = P.Two { b: c.next(), a: c.next() }; return match p over on Two { a, b } -> a * 100 + b end;'), 1101],
  // Enums inside enums, and equality on every level.
  [LEVEL + INNER + main('val p = Paint.Mixed { level: Level.High { by: 5, note: "z" }, color: Color.Green }; return match p over on Clear -> 0, on Flat { color } -> 1, on Mixed { level, color } -> match_level(level) end;')
    + '\nfnc match_level(Level l): int { return match l over on High { by } -> by, on Low -> 0 end; }', 5],
  [LEVEL + main('val a = Level.High { by: 1, note: "x" }; val b = Level.High { note: "x", by: 1 }; val c = Level.High { by: 1, note: "y" }; let int r = 0; if a eq b { set r <- r + 1; } if a neq c { set r <- r + 10; } if Level.Low eq Level.Low { set r <- r + 100; } if Level.Low eq a { set r <- r + 1000; } return r;'), 111],
  [LEVEL + INNER + main('val a = Paint.Mixed { level: Level.High { by: 5, note: "z" }, color: Color.Red }; val b = Paint.Mixed { level: Level.High { by: 5, note: "z" }, color: Color.Red }; val c = Paint.Mixed { level: Level.High { by: 5, note: "z" }, color: Color.Green }; return (a eq b ? 1 : 0) + (a eq c ? 10 : 0) + (Paint.Clear eq a ? 100 : 0);'), 1],
  // A conditional may build a value.
  [LEVEL + main('val x = 3 > 2 ? Level.High { by: 8, note: "" } : Level.Low; return match x over on High { by } -> by, on Low -> 0 end;'), 8],
  [LEVEL + 'pure fnc up(Level x): Level { return match x over on Low -> Level.High { by: 1, note: "" }, on High { by, note } -> Level.High { by: by + 1, note: note } end; }\n' + main('return match up(up(Level.Low)) over on High { by } -> by, on Low -> 0 end;'), 2],
  // A field of a class, a method, a module and a caught error.
  [LEVEL + 'define class C as pub let Level level; pub constructor(Level l) { self.level = l; } pub get(): Level { return self.level; } end\n'
    + 'fnc by_of(Level l): int { return match l over on High { by } -> by, on Low -> 100 end; }\n'
    + main('let c = new C(Level.High { by: 3, note: "a" }); val k = c.get(); set c.level <- Level.Low; return by_of(k) + by_of(c.level);'), 103],
  [LEVEL + 'define module m as pub fnc f(Level x): int { return match x over on High { by } -> by, on Low -> 0 end; } end\n' + main('return m.f(Level.High { by: 6, note: "" });'), 6],
  [LEVEL + 'fnc f(Level x): Level { try { if x eq Level.Low { throw new Error("no"); } return x; } catch (e) { return Level.High { by: 77, note: "" }; } }\n' + main('return match f(Level.Low) over on High { by } -> by, on Low -> 0 end;'), 77],
  // The brace form without fields, and variant names without their enum.
  [`define enum Color { Red, Green, Blue, }\n` + main('val c = Color.Green; return match c over on Red -> 1, on Green -> 2, on Blue -> 3 end;'), 2],
  // A block after a condition is not a list of fields.
  [`define enum Color { Red, Green }\n` + main('val c = Color.Red; if c eq Color.Red { return 4; } return 5;'), 4],
  // Braced match, where an arm may have no arrow.
  [LEVEL + main('val x = Level.High { by: 6, note: "" }; let int r = 0; match x over { on Low { set r <- 1; } on High { by } -> { set r <- by; } } return r;'), 6],
];

const REFUSED = [
  [LEVEL + main('val x = Level.High { by: 4 }; return 0;'), 'needs its fields: note'],
  [LEVEL + main('val x = Level.High; return 0;'), 'needs its fields: by, note'],
  [LEVEL + main('val x = Level.High { by: 4, note: "", by: 5 }; return 0;'), "'by' is given twice"],
  [LEVEL + main('val x = Level.High { by: "s", note: "" }; return 0;'), "field 'by' of Level.High must be int, found string"],
  [LEVEL + main('val x = Level.High { by: 4, nope: 5 }; return 0;'), "Level.High has no field 'nope'"],
  [LEVEL + main('val x = Level.Up { by: 4 }; return 0;'), "no variant 'Up'"],
  [LEVEL + main('val x = Level.Low { by: 4 }; return 0;'), "Level.Low has no field 'by'"],
  [LEVEL + main('val x = Level.Low; return match x over on High { by } -> by end;'), 'non-exhaustive match for Level'],
  [LEVEL + main('val x = Level.Low; return match x over on High { by } when by > 1 -> by, on Low -> 0 end;'), 'non-exhaustive match for Level'],
  [LEVEL + main('val x = Level.Low; return match x over on Low -> 1, on Low -> 2, on High -> 3 end;'), 'unreachable match arm 2'],
  [LEVEL + main('val x = Level.Low; return match x over on High { size } -> 1, on Low -> 0 end;'), "Level.High has no field 'size'"],
  [LEVEL + main('val x = Level.Low; return match x over on High { by, by } -> 1, on Low -> 0 end;'), 'named twice'],
  [LEVEL + INNER + main('val x = Level.Low; return match x over on Paint.Clear -> 1, on _ -> 0 end;'), 'has type Paint but the subject has type Level'],
  [LEVEL + main('return match 5 over on High { by } -> 1, on _ -> 0 end;'), 'is a variant of an enum, but the subject has type int'],
  [LEVEL + main('val x = Level.High { by: 1, note: "" }; return x.by;'), 'by'],
  [LEVEL + main('val x = Level.Low; return x < Level.Low ? 1 : 0;'), 'Level'],
  [LEVEL + INNER + main('return Level.Low eq Paint.Clear ? 1 : 0;'), 'same type'],
  ['define enum T { Leaf, Node { left: T } }\n' + main('return 0;'), "enum 'T' contains itself"],
  ['define enum A { X, Y { b: B } }\ndefine enum B { Z { a: A } }\n' + main('return 0;'), 'contains itself'],
  ['define class Crate as pub let int v = 0; end\ndefine enum S { One { box: Crate } }\n' + main('return 0;'), "field 'box' of S.One has type Crate"],
  ['define enum S { One { a: int, a: int } }\n' + main('return 0;'), "duplicate field 'a'"],
  ['define enum S { One, One }\n' + main('return 0;'), "duplicate variant 'One'"],
  ['define enum S { One, is_one(): bool { return true; } }\n' + main('return 0;'), 'a method in an enum is not supported'],
  ['define enum S { One(int) }\n' + main('return 0;'), 'write { name: type }'],
  [LEVEL + 'define actor A as\n receive(ActorMail<Level> mail): void { }\nend\n' + main('return 0;'), 'Level'],
  ['define enum S { One { a: Nope } }\n' + main('return 0;'), "unknown type 'Nope'"],
];

function compile(source, name) {
  const from = join(dir, `${name}.atto`), to = join(dir, `${name}.wasm`);
  writeFileSync(from, source + '\n');
  const result = spawnSync(compiler, [from, '-o', to], {encoding: 'utf8', timeout: 30000});
  assert.equal(result.error, undefined);
  return {result, to};
}

const failures = [];
function check(name, source, test) {
  try { test(); } catch (error) { failures.push(`${name}: ${error.message}\n${source}`); }
}
try {
  RUNS.forEach(([source, expected], i) => check(`runs ${i}`, source, () => {
    const {result, to} = compile(source, `p${i}`);
    assert.equal(result.status, 0, result.stderr);
    const bytes = readFileSync(to);
    assert.ok(WebAssembly.validate(bytes), 'invalid module');
    const module = new WebAssembly.Module(bytes);
    const imports = {};
    for (const {module: from, name, kind} of WebAssembly.Module.imports(module)) {
      assert.equal(kind, 'function');
      (imports[from] ??= {})[name] = () => 0;
    }
    const value = new WebAssembly.Instance(module, imports).exports.main();
    assert.equal(Number(value), expected);
  }));
  REFUSED.forEach(([source, expected], i) => check(`refused ${i}`, source, () => {
    const {result, to} = compile(source, `n${i}`);
    assert.equal(result.status, 1, 'the program was accepted');
    assert.ok((result.stderr + result.stdout).includes(expected), `expected "${expected}", got: ${result.stderr}${result.stdout}`);
    assert.ok(!existsSync(to), 'a refused program left a module');
  }));
} finally {
  rmSync(dir, {recursive: true, force: true});
}
if (failures.length) {
  console.error(failures.join('\n\n'));
  process.exit(1);
}
console.log(`ENUM_FIELDS_PASS runs=${RUNS.length} refused=${REFUSED.length}`);
