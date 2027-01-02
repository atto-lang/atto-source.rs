// Enums whose variants have fields (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md,
// 2027-01-01-enums-own-their-fields.md). Every field is a value here, so the enum is one too.
// Type arguments: 2027-01-01-generic-enum-variants.md.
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
const POLL = `define enum Poll<T> { Pending, Ready { value: T } }
define enum Either<L, R> { Left { value: L }, Right { value: R } }
define enum Reply<T, E = String> { Good { value: T }, Bad { error: E } }
fnc got(Poll<int> p): int { return match p over on Ready { value } -> value, on Pending -> -1 end; }
`;
const TREE = `define enum Tree<T> { Leaf, Node { left: Tree<T>, value: T, right: Tree<T> } }
fnc total(Tree<int> tree): int {
  return match tree over on Leaf -> 0, on Node { left, value, right } -> total(left) + value + total(right) end;
}
fnc insert(mut Tree<int> tree, int key): Tree<int> {
  do match take! tree over
    on Leaf -> { return Tree.Node { left: Tree.Leaf, value: key, right: Tree.Leaf }; }
    on Node { left, value, right } -> {
      if key < value { return Tree.Node { left: insert(take! left, key), value: value, right: right }; }
      return Tree.Node { left: left, value: value, right: insert(take! right, key) };
    }
  end
}
`;
const CRATE = `define class Crate as pub let int v; pub constructor(int n) { self.v = n; } pub get(): int { return self.v; } pub grow(mut self)(): void { self.v = self.v + 1; } end
define enum Shape { Empty, One { crate: Crate, n: int } }
fnc peek(Shape s): int { return match s over on Empty -> 0, on One { crate, n } -> crate.get() * 10 + n end; }
fnc open(mut Shape s): Crate { do match take! s over on One { crate } -> { return crate; } on Empty -> { return new Crate(0); } end }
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
   ` + main('let mut c = new C(); val p = P.Two { b: c.next(), a: c.next() }; return match p over on Two { a, b } -> a * 100 + b end;'), 1101],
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
    + main('let mut c = new C(Level.High { by: 3, note: "a" }); val k = c.get(); set c.level <- Level.Low; return by_of(k) + by_of(c.level);'), 103],
  [LEVEL + 'define module m as pub fnc f(Level x): int { return match x over on High { by } -> by, on Low -> 0 end; } end\n' + main('return m.f(Level.High { by: 6, note: "" });'), 6],
  [LEVEL + 'fnc f(Level x): Level { try { if x eq Level.Low { throw new Error("no"); } return x; } catch (e) { return Level.High { by: 77, note: "" }; } }\n' + main('return match f(Level.Low) over on High { by } -> by, on Low -> 0 end;'), 77],
  // The brace form without fields, and variant names without their enum.
  [`define enum Color { Red, Green, Blue, }\n` + main('val c = Color.Green; return match c over on Red -> 1, on Green -> 2, on Blue -> 3 end;'), 2],
  // A block after a condition is not a list of fields.
  [`define enum Color { Red, Green }\n` + main('val c = Color.Red; if c eq Color.Red { return 4; } return 5;'), 4],
  // Braced match, where an arm may have no arrow.
  [LEVEL + main('val x = Level.High { by: 6, note: "" }; let int r = 0; match x over { on Low { set r <- 1; } on High { by } -> { set r <- by; } } return r;'), 6],
  // Type arguments after the enum, in a clause, from the expected type and from the fields.
  [POLL + main('return got(Poll<int>.Ready { value: 1 }) + got(Poll<T=int>.Ready { value: 20 }) + got(Poll<int>.Pending) * 100;'), -79],
  [POLL + main('val a = Poll.Pending with <T=int>; val b = Poll.Ready { value: 5 } with <int>; return got(a) + got(b);'), 4],
  [POLL + main('let Poll<int> a = Poll.Pending; val b = Poll.Ready { value: 7 }; set a <- b; return got(a) + got(Poll.Pending);'), 6],
  [POLL + 'fnc make(int n): Poll<int> { if n > 3 { return Poll.Ready { value: n }; } return Poll.Pending; }\n' + main('return got(make(2)) * 10 + got(make(9));'), -1],
  [POLL + main('let Poll<int> a = 3 > 2 ? Poll.Ready { value: 4 } : Poll.Pending; return got(a);'), 4],
  [POLL + main('val a = Poll.Ready { value: 3 }; let int r = 0; if a eq Poll.Ready { value: 3 } { set r <- 1; } if a neq Poll.Pending { set r <- r + 10; } return r;'), 11],
  // One argument written, the other from the field; defaults.
  [POLL + main('val f = Either.Left { value: 7 } with <R=String>; return match f over on Left { value } -> value, on Right { value } -> value eq "x" ? 1 : 0 end;'), 7],
  [POLL + main('let Either<int, String> f = Either.Right { value: "x" }; return match f over on Left { value } -> value, on Right { value } -> value eq "x" ? 1 : 0 end;'), 1],
  [POLL + 'fnc ok(Reply<int> r): int { return match r over on Good { value } -> value, on Bad { error } -> error eq "no" ? 50 : 0 end; }\n' + main('return ok(Reply.Good { value: 2 }) + ok(Reply.Bad { error: "no" });'), 52],
  // Copies with different arguments in one program, also nested, and with enums as arguments.
  [POLL + LEVEL + main('val a = Poll.Ready { value: "s" }; val b = Poll.Ready { value: Poll.Ready { value: 9 } }; val c = Poll.Ready { value: Level.High { by: 4, note: "" } }; val d = Poll.Ready { value: 2.5 }; let int r = 0; do match a over on Ready { value } -> { if value eq "s" { set r <- 1; } } on Pending -> { } end do match b over on Ready { value } -> { set r <- r + got(value) * 10; } on Pending -> { } end do match c over on Ready { value } -> { do match value over on High { by } -> { set r <- r + by * 100; } on Low -> { } end } on Pending -> { } end do match d over on Ready { value } -> { if value > 2.0 { set r <- r + 1000; } } on Pending -> { } end return r;'), 1491],
  [POLL + 'define enum Pair2<A> { Both { left: Poll<A>, right: A } }\n' + main('val p = Pair2.Both { left: Poll.Ready { value: 5 }, right: 6 }; val q = Pair2.Both { left: Poll.Pending, right: 1 } with <A=int>; return match p over on Both { left, right } -> got(left) * 10 + right end;'), 56],
  // A pattern may repeat the type arguments. A variant may have no field of type T.
  [POLL + main('let Poll<int> a = Poll.Pending; return match a over on Poll<int>.Ready { value } -> value, on Poll.Pending -> 3 end;'), 3],
  ['define enum Tag<T> { A, B }\n' + main('val t = Tag<String>.B; return match t over on A -> 1, on B -> 2 end;'), 2],
  // The first value of a class field.
  [POLL + LEVEL + 'define class C as pub let Level level = Level.High { by: 3, note: "a" }; pub let Poll<int> poll = Poll.Pending; pub let int n = 5; end\n'
    + main('let mut c = new C(); val l = c.level; set c.poll <- Poll.Ready { value: 40 }; return c.n + got(c.poll) + (c.n - 5) * got(c.poll) + match_by(l);') + '\nfnc match_by(Level l): int { return match l over on High { by } -> by * 100, on Low -> 0 end; }', 345],
  // An enum that contains itself: lend it, take it apart, build it again.
  [TREE + main('val a = insert(insert(insert(Tree<int>.Leaf, 5), 3), 9); return total(a) * 100 + total(a);'), 1717],
  [TREE + main('let Tree<int> t = Tree.Leaf; val b = Tree.Node { left: take! t, value: 4, right: Tree.Leaf }; return total(b);'), 4],
  // Objects as fields: lent twice, then taken.
  [CRATE + main('val s = Shape.One { crate: new Crate(4), n: 2 }; val a = peek(s) + peek(s); val c = open(take! s); return a * 10 + c.get();'), 844],
  [CRATE + main('val c = new Crate(4); val s = Shape.One { crate: take! c, n: 2 }; do match take! s over on One { crate, n } -> { return crate.get() + n; } on Empty -> { return 0; } end'), 6],
  [CRATE + 'fnc make(int n): Shape { val c = new Crate(n); return Shape.One { crate: c, n: n }; }\n' + main('return match make(3) over on One { crate } -> crate.get(), on Empty -> 0 end;'), 3],
  // An arm that binds only values holds nothing.
  [CRATE + main('let s = Shape.One { crate: new Crate(4), n: 2 }; do match s over on One { n } -> { val c = open(take! s); return c.get() * 10 + n; } on Empty -> { return 0; } end'), 42],
  // A type argument that is an object, also when only the field says so.
  [CRATE + POLL + main('val p = Poll.Ready { value: new Crate(8) }; return match p over on Ready { value } -> value.get(), on Pending -> 0 end;'), 8],
  [CRATE + POLL + main('let Poll<Crate> p = Poll.Pending; return match p over on Ready { value } -> value.get(), on Pending -> 1 end;'), 1],
  // Two enums that contain each other, and one inside another generic one.
  ['define enum A { X, Y { b: B } }\ndefine enum B { Z { a: A, n: int } }\nfnc fa(A a): int { return match a over on X -> 1, on Y { b } -> fb(b) end; }\nfnc fb(B b): int { return match b over on Z { a, n } -> fa(a) + n end; }\n'
    + main('return fa(A.Y { b: B.Z { a: A.Y { b: B.Z { a: A.X, n: 10 } }, n: 100 } });'), 111],
  [POLL + 'define enum Chain { Link { next: Poll<Chain>, n: int } }\nfnc sum(Chain c): int { return match c over on Link { next, n } -> n + rest(next) end; }\nfnc rest(Poll<Chain> p): int { return match p over on Ready { value } -> sum(value), on Pending -> 0 end; }\n'
    + main('return sum(Chain.Link { next: Poll.Ready { value: Chain.Link { next: Poll.Pending, n: 2 } }, n: 40 });'), 42],
  // Arrays as fields.
  ['define enum Bag { Empty, Full { items: Array<int> } }\nfnc count(Bag b): int { return match b over on Full { items } -> items.size + items[0], on Empty -> 0 end; }\n'
    + main('val b = Bag.Full { items: [7, 8, 9] }; return count(b) * 10 + count(b);'), 110],
  // Lent fields stay lent through a nested match; a loop lends again every time.
  [TREE + main('val t = insert(insert(Tree<int>.Leaf, 5), 3); let int r = 0; for (let int i = 0; i < 3; i++) { do match t over on Node { left } -> { do match left over on Node { value } -> { set r <- r + value; } on Leaf -> { } end } on Leaf -> { } end } return r;'), 9],
  // Take a tree apart, then a part of it; the other part stays usable.
  [TREE + main('val t = insert(insert(Tree<int>.Leaf, 5), 3); do match take! t over on Node { left, right } -> { do match take! left over on Node { value } -> { return value + total(right); } on Leaf -> { } end } on Leaf -> { } end return 0;'), 3],
  // A binding for the whole value owns it after `match take!`.
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 4 }; do match take! s over on Empty -> { return 0; } on other -> { return peek(other); } end'), 14],
];

const REFUSED = [
  [POLL + main('val d = Poll.Pending; return 0;'), 'nothing says what T of Poll is'],
  [POLL + main('val d = Either.Left { value: 1 }; return 0;'), 'nothing says what R of Either is'],
  [POLL + main('let Poll<int> p = Poll.Ready { value: "a" }; return 0;'), "field 'value' of Poll.Ready must be int, found string"],
  [POLL + main('let Poll<int> p = Poll<bool>.Pending; return 0;'), 'Poll<bool>'],
  [POLL + main('return got(Poll<bool>.Pending);'), 'Poll<bool>'],
  [POLL + main('val p = Poll<int, int>.Pending; return 0;'), '1 type parameter(s), found 2'],
  [POLL + main('val p = Poll<int>.Pending with <T=int>; return 0;'), 'written twice'],
  [POLL + 'fnc identity(int x): int { return x; }\n' + main('val p = identity(42) with <T=int>; return 0;'), 'can only follow a variant'],
  [POLL + LEVEL + main('val p = Level.Low with <T=int>; return 0;'), "Level has no type parameter 'T'"],
  [POLL + main('let Either<int, int> e = Either.Left { value: 7 } with <R=bool>; return 0;'), 'Either<int, bool>'],
  [POLL + main('val p = Poll<U=int>.Pending; return 0;'), "no type parameter 'U'"],
  [POLL + 'fnc f(Poll p): int { return 0; }\n' + main('return 0;'), 'nothing says what T of Poll is'],
  [POLL + main('let Poll<int> a = Poll.Pending; return match a over on Poll<bool>.Pending -> 1, on _ -> 2 end;'), 'Poll<bool>'],
  [POLL + main('val a = Poll.Ready { value: 1 }; val b = Poll.Ready { value: true }; return a eq b ? 1 : 0;'), 'same type'],
  ['define enum Two<T, T> { A }\n' + main('return 0;'), 'declared twice'],
  ['define enum Two<T> { A { x: U } }\n' + main('return 0;'), "unknown type 'U'"],
  ['define enum Deep<T> { Leaf, Node { next: Deep<Deep<T>> } }\n' + main('return 0;'), 'Deep'],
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
  ['define enum T { Node { left: T } }\n' + main('return 0;'), "no value of enum 'T' can exist"],
  ['define enum A { Y { b: B } }\ndefine enum B { Z { a: A } }\n' + main('return 0;'), 'can exist'],
  // Ownership (the table of atto-spec decisions/2027-01-01-enums-own-their-fields.md).
  [CRATE + main('val b = new Crate(1); val s = Shape.One { crate: b, n: 1 }; return 0;'), 'take! b or copy! b'],
  [CRATE + main('val b = new Crate(1); val s = Shape.One { crate: borrow! b, n: 1 }; return 0;'), 'E_'],
  [CRATE + main('val b = new Crate(1); val s = Shape.One { crate: take! b, n: 1 }; return b.get();'), 'E_MOVED'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on One { crate } -> { val c = take! crate; } on Empty -> { } end return 0;'), 'E_BORROW'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on One { crate } -> { val c = open(take! s); return crate.get(); } on Empty -> { } end return 0;'), 'E_BORROW'],
  [CRATE + main('let s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on One { crate } -> { set s <- Shape.Empty; return crate.get(); } on Empty -> { } end return 0;'), 'E_'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on One { crate } -> { crate.grow(); } on Empty -> { } end return 0;'), 'E_'],
  [CRATE + 'fnc leak(Shape s): Crate { do match s over on One { crate } -> { return crate; } on Empty -> { return new Crate(0); } end }\n' + main('return 0;'), 'E_'],
  [CRATE + 'fnc leak(Shape s): Shape { do match s over on One { crate } -> { return Shape.One { crate: crate, n: 1 }; } on Empty -> { return Shape.Empty; } end }\n' + main('return 0;'), 'E_'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; val c = open(take! s); return peek(s);'), 'E_MOVED'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; for (let int i = 0; i < 2; i++) { do match take! s over on One { crate } -> { } on Empty -> { } end } return 0;'), 'E_MOVED'],
  [CRATE + 'fnc keep(mut Crate c): bool { val d = take! c; return true; }\n' + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match take! s over on One { crate } when keep(take! crate) -> { } on _ -> { } end return 0;'), 'E_'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; let Crate kept = new Crate(2); do match s over on One { crate } -> { set kept <- crate; } on Empty -> { } end val t = take! s; return kept.get();'), 'E_'],
  [CRATE + main('val s = Shape.Empty; val t = Shape.Empty; return s eq t ? 1 : 0;'), 'E_'],
  [CRATE + main('val s = Shape.Empty; val t = copy! s; return 0;'), 'E_'],
  [CRATE + main('val s = Shape.Empty; val t = share! s; return 0;'), 'E_'],
  [CRATE + main('val s = Shape.Empty; stdio.println(s); return 0;'), 'printing a Shape value'],
  [CRATE + main('val s = new Shape(); return 0;'), 'E_'],
  ['define enum S { One { a: int, a: int } }\n' + main('return 0;'), "duplicate field 'a'"],
  ['define enum S { One, One }\n' + main('return 0;'), "duplicate variant 'One'"],
  ['define enum S { One, is_one(): bool { return true; } }\n' + main('return 0;'), 'a method in an enum is not supported'],
  ['define enum S { One(int) }\n' + main('return 0;'), 'write { name: type }'],
  [LEVEL + 'define actor A as\n receive(ActorMail<Level> mail): void { }\nend\n' + main('return 0;'), 'Level'],
  [CRATE + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on Empty -> { return 0; } on other -> { val k = take! other; return 1; } end'), 'E_BORROW'],
  [CRATE + 'fnc grow_it(mut Crate c): void { c.grow(); }\n' + main('val s = Shape.One { crate: new Crate(1), n: 1 }; do match s over on One { crate } -> { grow_it(borrow! crate); } on Empty -> { } end return peek(s);'), 'E_BORROW'],
  [TREE + main('val a = insert(Tree<int>.Leaf, 5); val b = Tree.Node { left: take! a, value: 1, right: take! a }; return 0;'), 'E_MOVED'],
  [TREE + 'fnc two(Tree<int> a, mut Tree<int> b): int { val c = take! b; return total(a) + total(c); }\n' + main('val t = insert(Tree<int>.Leaf, 5); return two(t, take! t);'), 'E_BORROW'],
  ['define enum S { One { a: Nope } }\n' + main('return 0;'), "unknown type 'Nope'"],
];

function compile(source, name) {
  const from = join(dir, `${name}.atto`), to = join(dir, `${name}.wasm`);
  writeFileSync(from, source + '\n');
  const result = spawnSync(compiler, [from, '-o', to], {encoding: 'utf8', timeout: 30000});
  assert.equal(result.error, undefined);
  return {result, to};
}

// A loop may move an enum or a field from outside it only if it ends after that.
const SLOT = `define class Item as
  pub let int size;
  pub constructor(int size) { self.size = size; }
end
define enum Slot { Empty, Full { item: Item } }
`;
RUNS.push(
  [SLOT + `pub fnc main(): int { let Slot s = Slot.Full { item: new Item(5) }; while true { match take! s over on Slot.Empty -> { return 1; } on Slot.Full { item } -> { return item.size; } end } return 0; }`, 5],
  [SLOT + `pub fnc main(): int { let int n = 0; let Slot s = Slot.Full { item: new Item(5) }; for let int i = 0; i < 3; i++ { if i == 1 { let Slot t = take! s; match t over on Slot.Empty -> { set n <- 1; } on Slot.Full { item } -> { set n <- item.size; } end break; } } return n; }`, 5],
  [SLOT + `pub fnc main(): int { let int n = 0; let Slot s = Slot.Full { item: new Item(5) }; match take! s over on Slot.Empty -> { return 1; } on Slot.Full { item } -> { for let int i = 0; i < 3; i++ { let Item k = take! item; set n <- n + k.size; break; } } end return n; }`, 5],
  [SLOT + `pub fnc main(): int { let Item k = new Item(6); while true { let Slot s = Slot.Full { item: take! k }; match s over on Slot.Empty -> { return 1; } on Slot.Full { item } -> { return item.size; } end } return 0; }`, 6],
);
REFUSED.push(
  [SLOT + `pub fnc main(): int { let Slot s = Slot.Full { item: new Item(5) }; for let int i = 0; i < 3; i++ { let Slot t = take! s; break; } match s over on Slot.Empty -> { return 1; } on Slot.Full { item } -> { return item.size; } end return 0; }`, 'E_MOVED'],
  [SLOT + `pub fnc main(): int { let int n = 0; let Slot s = Slot.Full { item: new Item(5) }; for let int i = 0; i < 3; i++ { match take! s over on Slot.Empty -> { set n <- 1; } on Slot.Full { item } -> { set n <- n + item.size; } end } return n; }`, 'E_MOVED'],
  [SLOT + `pub fnc main(): int { let int n = 0; let Slot s = Slot.Full { item: new Item(5) }; match take! s over on Slot.Empty -> { return 1; } on Slot.Full { item } -> { for let int i = 0; i < 3; i++ { let Item k = take! item; set n <- n + k.size; } } end return n; }`, 'E_MOVED'],
  [SLOT + `pub fnc main(): int { let Item k = new Item(6); let int n = 0; for let int i = 0; i < 3; i++ { let Slot s = Slot.Full { item: take! k }; set n <- n + 1; } return n; }`, 'E_MOVED'],
);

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
  // The index names the concrete type, and building a variant is not a call.
  check('index', 'next', () => {
    const from = join(dir, 'index.atto'), to = join(dir, 'index.json');
    writeFileSync(from, POLL + main('val p = Poll.Ready { value: got(Poll.Pending) }; return got(p);') + '\n');
    const result = spawnSync(compiler, ['--check', from, '--index', to, '--index-unit', 'u'], {encoding: 'utf8', timeout: 30000});
    assert.equal(result.status, 0, result.stderr);
    const facts = readFileSync(to, 'utf8').trim().split('\n').map(line => JSON.parse(line));
    assert.equal(facts.find(fact => fact.kind === 'binding' && fact.id === 'main/0#p@0').type, 'Poll<int>');
    assert.deepEqual(facts.filter(fact => fact.kind === 'call').map(fact => fact.callee), ['got/1', 'got/1']);
  });
} finally {
  rmSync(dir, {recursive: true, force: true});
}
if (failures.length) {
  console.error(failures.join('\n\n'));
  process.exit(1);
}
console.log(`ENUM_FIELDS_PASS runs=${RUNS.length} refused=${REFUSED.length}`);
