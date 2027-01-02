// Real compiler-to-Wasm candidate; no host-side matching oracle.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, rm, stat} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const attoc = process.env.ATTOC || 'target/release/attoc';
const program = (subject, arms) => 'pub fnc main(): int { return match ' + subject + ' over ' + arms + ' end; }';
const pass = [
  // A block arm that returns may sit beside value arms.
  'pub fnc main(): int { return match<int> 5 over on 5 -> { return 42; } _ -> 0 end; }',
  'const Pattern[] ps = [on 5, is int]; '+program('7','in ps -> 42'),
  'const Pattern[] ps = [on 5, is int]; '+program('5','in ps -> 42'),
  'const Pattern[] ps = [on 5, is int]; '+program('5','in ps when false -> 0, on _ -> 42'),
  'type X = int | bool; const Pattern p = is X; '+program('7','on p -> 42'),
  'type X = int; type Y = X | bool; const Pattern[] z = [is Y]; '+program('true','is in z -> 42'),
  'type X = int | bool; '+program('7','is in [X,string] -> 42'),
  'const Pattern p = on 5; pub fnc main(): int { return match |5| over on p -> 42, on _ -> 0 end; }',
  'const Pattern[] z = [on 1,on 2]; pub fnc main(): int { return match |(1 + 1)| over in z -> 42, on _ -> 0 end; }',
  'const Pattern p = on 5; '+program('5','on p -> 42, on _ -> 0'),
  'const Pattern p = in [5,6,7]; '+program('6','on p -> 42, on _ -> 0'),
  'const Pattern[] z = [on 1,in [2,3],on true]; '+program('3','in z -> 42, on _ -> 0'),
  'const Pattern[] z = [on 1,on true]; '+program('true','in z -> 42, on _ -> 0'),
  'const Pattern[] z = [is int,is bool]; '+program('7','is in z -> 42'),
  program('3','in [on 1,in [2,3]] -> 42, on _ -> 0'),
  'const Pattern p = is Int; '+program('7','on p -> 42'),
  'const Pattern[] z = [on true,on false]; '+program('false','in z -> 42'),
  'const Pattern[] z = [on 1,on 2]; '+program('2','in z when false -> 0, in z -> 42, on _ -> 0'),
  program('2','in [0,1,2] -> 42, on _ -> 0'),
  program('7','in [0,1,2] -> 0, on _ -> 42'),
  program('7','is in [int, string] -> 42'),
  program('true','is in [int, bool] -> 42'),
  program('2','on 0 -> 0, is in [int, bool] -> 42'),
  program('7','in [0,1,2] when (4 / 2) eq 2 -> 0, on _ -> 42'),
  program('2','on 2 -> 42, in [1,2,3] -> 0, on _ -> 0'),
  program('2','in [1,2] when false -> 0, in [1,2] -> 42, on _ -> 0'),
  program('-9223372036854775808','in [-9223372036854775808, 0] -> 42, on _ -> 0'),
  'fnc get(): int { return 2; } ' + program('get()','in [1,2] -> 42, on _ -> 0')
];
const fail = [
  'const Pattern[] ps = [on 5, is int]; '+program('5','is in ps -> 42'),
  'const Pattern[] ps = [on 5, is int]; pub fnc main(): int { return ps; }',
  'const Pattern[] ps = [on 5, is int]; '+program('true','in ps -> 42, on _ -> 0'),
  'type X = Y; type Y = X; '+program('7','on _ -> 42'),
  'type X = int; type Y = X | Int; '+program('7','on _ -> 42'),
  'type X = int; const Pattern X = on 5; '+program('7','on _ -> 42'),
  'type X = int; pub fnc main(): int { return X; }',
  'const Pattern p = on 5; pub fnc main(): int { return match |5 over on p -> 42, on _ -> 0 end; }',
  'const Pattern p = on 5; pub fnc main(): int { return match |5,6| over on p -> 42, on _ -> 0 end; }',
  'const Pattern p = on 5; pub fnc main(): int { return p; }',
  'const Pattern p = on q; const Pattern q = on p; '+program('2','on _ -> 42'),
  'const Pattern[] z = [on 1,2]; '+program('2','on _ -> 42'),
  'const Pattern[] z = [is int,on 1]; '+program('2','is in z -> 42'),
  'const Pattern[] z = [on 1,on 1]; '+program('2','on _ -> 42'),
  'const Pattern[] z = [is int,is Int]; '+program('2','on _ -> 42'),
  'const Pattern p = on 1; '+program('1','in p -> 42, on _ -> 0'),
  'const Pattern[] z = [on 1]; '+program('1','on z -> 42, on _ -> 0'),
  'const Pattern p = on 1; fnc f(Pattern x): int { return 42; } pub fnc main(): int { return f(p); }',
  'const Pattern[] z = [on 1,on 2]; '+program('2','in z -> 42, on 2 -> 0, on _ -> 0'),
  // A guard is still statically checked even when its pattern cannot match.
  program('7','in [0,1,2] when Integer.div_trunc(true, 1) eq 1 -> 0, on _ -> 42'),
  program('2','in [2,2] -> 42, on _ -> 0'),
  program('7','is in [int,int] -> 42'),
  program('7','is in [string,String] -> 42'),
  program('7','is in [] -> 42'),
  program('7','is in [int,42] -> 42'),
  program('7','is in [int,bool] -> 42, on _ -> 0'),
  program('7','is in [string,bool] -> 42, on _ -> 0'),
  program('2','in [] -> 42, on _ -> 0'),
  program('2','in [1,2] -> 42, on 2 -> 0, on _ -> 0'),
  program('2','in [1,2] -> 42'),
  program('true','in [1,2] -> 42, on _ -> 0'),
  program('2','in values -> 42, on _ -> 0'),
  program('2','in [1,true] -> 42, on _ -> 0')
];
// Imperative scalar switch: actual guest positives and no-artifact negatives.
pass.push(...[
  "pub fnc main(): int { do switch 7 over case 7, 8: return 42; case -1: return 0; default: return 0; end; }",
  "pub fnc main(): int { switch 8 over { case 7, 8: return 42; case -1: return 0; default: return 0; } }",
  "pub fnc main(): int { do switch -1 over case 7, 8: return 0; case -1: return 42; default: return 0; end; }",
  "pub fnc main(): int { switch 5 over { case 7, 8: return 0; case -1: return 0; default: return 42; } }",
  "pub fnc main(): int { do switch -9223372036854775808 over case -9223372036854775808, 0: return 42; default: return 0; end; }",
  "pub fnc main(): int { let n = 0; do switch 7 over case 7: set n <- 42; default: set n <- 0; end; return n; }",
  "pub fnc main(): int { switch 7 over { case 7: do switch 8 over case 8: return 42; default: return 0; end; default: return 0; } }",
  "fnc subject(): int { return 8; } pub fnc main(): int { do switch subject() over case 7, 8: return 42; default: return 0; end; }"
]);
fail.push(...[
  "pub fnc main(): int { switch 7 over case 7: return 42; default: return 0; end; }",
  "pub fnc main(): int { do switch 7 over case 7, 8: return 42; case 8, 9: return 0; default: return 0; end; }",
  "pub fnc main(): int { do switch 7 over case 0, -0: return 42; default: return 0; end; }",
  "pub fnc main(): int { switch 7 over { case 7: return 42; default: return 0; end; } }",
  "pub fnc main(): int { do switch 7 over case 7: return 42; default: return 0; }",
  "pub fnc main(): int { do switch 7 over case 7: return 42; end; }",
  "pub fnc main(): int { do switch 7 over default: return 42; case 7: return 0; end; }",
  "pub fnc main(): int { do switch 7 over case 7, true: return 42; default: return 0; end; }",
  "pub fnc main(): int { do switch 7 over case 7: return 42; default: return false; end; }",
  "pub fnc main(): int { do switch 7 over case 9223372036854775808: return 42; default: return 0; end; }"
]);
// Scalar predicate dispatch: overlap order, typed dead branches, no mixed lists.
pass.push(...[
  "fnc classify(int v): int { do switch v over case 7, 8: return 0; case v < 5: return 42; default: return 0; end; } pub fnc main(): int { return classify(4); }",
  "fnc classify(int v): int { switch v over { case v >= 5: return 42; case 7, 8: return 0; default: return 0; } } pub fnc main(): int { return classify(7); }",
  "fnc classify(int v): int { do switch v over case 7, 8: return 42; case v >= 5: return 0; default: return 0; end; } pub fnc main(): int { return classify(7); }",
  "fnc classify(int v): int { switch v over { case 7, 8: return 0; case v < 5: return 0; default: return 42; } } pub fnc main(): int { return classify(5); }",
  "fnc classify(int v): int { do switch v over case v < -1: return 42; case 7: return 0; default: return 0; end; } pub fnc main(): int { return classify(-2); }",
  "fnc classify(int v): int { do switch v over case 7: return 0; case 5 < v: return 42; default: return 0; end; } pub fnc main(): int { return classify(6); }"
]);
fail.push(...[
  "fnc classify(int v): int { do switch v over case 7: return 42; case v < 5, 8: return 0; default: return 0; end; } pub fnc main(): int { return classify(4); }",
  "fnc classify(int v): int { do switch v over case 7: return 42; case v: return 0; default: return 0; end; } pub fnc main(): int { return classify(4); }",
  "fnc classify(int v): int { do switch v over case 7: return 42; case v < true: return 0; default: return 0; end; } pub fnc main(): int { return classify(4); }",
  "fnc classify(int v): int { do switch v over case 7: return 42; case v < 5: return false; default: return 0; end; } pub fnc main(): int { return classify(7); }",
  "fnc classify(int v): int { do switch v over case 7: return 42; case v < missing: return 0; default: return 0; end; } pub fnc main(): int { return classify(7); }"
]);
// Direct compile-time descriptors: element order and nested membership are distinct.
pass.push(...[
  'const Pattern[] ps = [on 5, on 7]; '+program('7','ps[0] -> 0, ps[1] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 7, on 5]; '+program('7','ps[0] -> 42, ps[1] -> 0, _ -> 0'),
  'const Pattern p = on 5; '+program('5','p -> 42, _ -> 0'),
  'const Pattern[] ps = [in [2,3], on 7]; '+program('3','ps[0] -> 42, ps[1] -> 0, _ -> 0'),
  'const Pattern[] ps = [on 5, on 7]; '+program('5','ps[0] when false -> 0, ps[0] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5, is int]; '+program('7','ps[1] -> 42'),
  'const Pattern[] ps = [on 5, on 7]; pub fnc main(): int { do match 7 over ps[0] -> { return 0; } ps[1] -> { return 42; } _ -> { return 0; } end }'
]);
fail.push(...[
  'const Pattern[] ps = [on 5, on 7]; '+program('5','ps[2] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; '+program('5','ps[-1] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; '+program('5','ps[9223372036854775808] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; '+program('5','ps[0 + 0] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; '+program('5','ps[i] -> 42, _ -> 0'),
  'const Pattern p = on 5; '+program('5','p[0] -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; '+program('5','ps -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5]; pub fnc main(): int { const int ps = 5; return match 5 over ps[0] -> 42, _ -> 0 end; }',
  'const Pattern[] ps = [on 5]; pub fnc main(): int { return ps[0]; }',
  program('5','missing -> 42, _ -> 0'),
  program('5','5 -> 42, _ -> 0'),
  'const Pattern[] ps = [on 5, on 7]; '+program('5','ps[0] -> 42, ps[0] -> 0, _ -> 0')
]);
// Recover previously tested ADT discard and lazy binding semantics (#246/#259).
const opt = 'fnc value(): Option<int> { return Some(42); } ';
const none = 'fnc value(): Option<int> { return None; } ';
const ok = 'fnc value(): Result<int,int> { return Ok(42); } ';
const err = 'fnc value(): Result<int,int> { return Err(42); } ';
pass.push(...[
  opt+program('value()','Some(n) -> n, None -> 0'),
  opt+program('value()','Some() -> 42, None -> 0'),
  opt+program('value()','Some(_) -> 42, None -> 0'),
  none+program('value()','Some(n) -> 0, None -> 42'),
  ok+program('value()','Ok(n) -> n, Err() -> 0'),
  err+program('value()','Ok(_) -> 0, Err(n) -> n'),
  opt+program('value()','Some(n) when n > 100 -> 0, Some(n) when n eq 42 -> n, Some() -> 1, None -> 0'),
  none+program('value()','Some(n) when n eq 0 -> 0, Some() -> 1, None -> 42'),
  none+'fnc observe(int n): bool { stdio.println("unexpected guard"); return n eq 0; } '+program('value()','Some(n) when observe(n) -> 0, Some() -> 1, None -> 42'),
  opt+'fnc observe(int n): bool { stdio.println("unexpected guard"); return n eq 42; } '+program('value()','Some(n) when n eq 42 -> n, Some(n) when observe(n) -> 1, Some() -> 0, None -> 0'),
  opt+program('value()','on Some() -> 42, on None -> 0'),
  opt+'pub fnc main(): int { let result = 0; match value() over Some(n) when n eq 42 -> { set result <- n; } Some(n) when n > 0 -> { set result <- 99; } Some() -> { set result <- 1; } None -> { set result <- 2; } end return result; }'
]);
fail.push(...[
  opt+program('value()','Some() -> n, None -> 0'),
  opt+program('value()','Some(_) -> _ , None -> 0'),
  opt+program('value()','Some(n) when n > 0 -> n, None -> 0'),
  opt+program('value()','Some() -> 42, Some(_) -> 1, None -> 0'),
  opt+program('value()','Some() -> 42, None() -> 0'),
  opt+program('value()','Ok(n) -> n, _ -> 0'),
  opt+program('value()','Some(n,m) -> n, None -> 0'),
  opt+program('value()','Some() when missing eq 1 -> 42, Some() -> 1, None -> 0'),
  'fnc value(): Option<int> { return Some(); } '+program('value()','Some() -> 42, None -> 0'),
  opt+'pub fnc main(): int { match value() over Some(n) -> { val unused = n; } None -> { val unused = 0; } end return n; }'
]);
// Typed return-position match: exact result ascription, no implicit conversions.
pass.push(...[
  'const Pattern[] ps = [on 5,on 7]; pub fnc main(): int { return match<int> 7 over ps[0] -> 0, ps[1] -> 42, _ -> 0 end; }',
  opt+'pub fnc main(): int { return match<int> value() over Some(n) -> n, None -> 0 end; }',
  'fnc choose(): bool { return match<bool> 5 over on 5 -> true, _ -> false end; } pub fnc main(): int { if choose() then return 42; fi return 0; }',
  'fnc choose(): float { return match<float> 5 over on 5 -> 42.0, _ -> 0.0 end; } pub fnc main(): int { if choose() eq 42.0 then return 42; fi return 0; }'
]);
fail.push(...[
  'pub fnc main(): int { return match<int> 5 over on 5 -> true, _ -> 0 end; }',
  'pub fnc main(): int { return match<bool> 5 over on 5 -> true, _ -> false end; }',
  'pub fnc main(): int { return match<int> 5 over on 5 -> 42, _ -> false end; }',
  'pub fnc main(): int { return match<float> 5 over on 5 -> 42, _ -> 0 end; }',
  'pub fnc main(): int { return match<void> 5 over _ -> 42 end; }'
]);
pass.push(...[
  'const Pattern p = match |x| -> x eq 5 || x eq 4294967301; pub fnc main(): int { return match<int> 4294967301 over p -> 42, _ -> 0 end; }',
  'const Pattern p = match |x| -> x eq 5 || x eq 4294967301; pub fnc main(): int { return match<int> 6 over p -> 0, _ -> 42 end; }',
  'const Pattern[] ps = [on 1,match |x| -> x eq -9223372036854775808 || x eq 7]; pub fnc main(): int { return match<int> 7 over ps[0] -> 0, ps[1] -> 42, _ -> 0 end; }'
]);
fail.push(...[
  'const Pattern p = match |x| -> y eq 5; pub fnc main(): int { return 42; }',
  'const Pattern p = match |x| -> x eq y; pub fnc main(): int { return 42; }',
  'const Pattern p = match |x| -> x eq 5 || x eq 5; pub fnc main(): int { return 42; }',
  'const Pattern p = match |x| -> x eq true; pub fnc main(): int { return 42; }',
  'const Pattern p = match |x| -> call(x); pub fnc main(): int { return 42; }'
]);

// Shared direct descriptor i64 and semantic coverage controls.
pass.push(...["const Pattern[] ps = [on 1,on 4294967297]; fnc classify(int x): int { return match<int> x over ps[0] -> 0, ps[1] -> 42, _ -> 0 end; } pub fnc main(): int { return classify(4294967297); }","const Pattern[] ps = [on 1,on 4294967297]; fnc classify(int x): int { return match<int> x over ps[0] -> 42, ps[1] -> 0, _ -> 0 end; } pub fnc main(): int { return classify(1); }"]);
fail.push(...["const Pattern[] ps = [on 5,on 5]; fnc classify(int x): int { return match<int> x over ps[0] -> 42, ps[1] -> 0, _ -> 0 end; } pub fnc main(): int { return classify(5); }","const Pattern[] ps = [on 5,on 7]; fnc classify(int x): int { return match<int> x over ps[0] -> 42, ps[1] -> 0 end; } pub fnc main(): int { return classify(5); }"]);
// Closed named equality patterns, real Wasm execution.
pass.push(...["define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Alias -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(-7) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(-7); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(1) -> 0, P.Exactly(4294967297) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(4294967297); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(-9223372036854775808) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(-9223372036854775808); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(9223372036854775807) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(9223372036854775807); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 0, _ -> 42 end; } pub fnc main(): int { return classify(6); }"]);
fail.push(...["define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42, P.Alias -> 0, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42, P.Exactly(5) -> 0, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(true) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Exactly(x) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Missing -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> P.B B -> P.A end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> P.A end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five when false -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42, in [5,7] -> 0, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(bool x): int { return match<int> x over P.Five -> 42, _ -> 0 end; } pub fnc main(): int { return classify(true); }","define enum P as Five -> on 5 Alias -> P.Five Exactly(int x) -> on x end fnc classify(int x): int { return match<int> x over P.Five -> 42, _ -> false end; } pub fnc main(): int { return classify(5); }"]);
// Named closed ranges, shared source fixtures.
pass.push(...["define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, Sign.Zero -> 0, Sign.Positive -> 1 end; } pub fnc main(): int { return classify(-9223372036854775808); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, Sign.Zero -> 0, Sign.Positive -> 1 end; } pub fnc main(): int { return classify(-1); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 0, Sign.Zero -> 42, Sign.Positive -> 1 end; } pub fnc main(): int { return classify(0); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 0, Sign.Zero -> 1, Sign.Positive -> 42 end; } pub fnc main(): int { return classify(1); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 0, Sign.Zero -> 1, Sign.Positive -> 42 end; } pub fnc main(): int { return classify(9223372036854775807); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Positive -> 42, Sign.Negative -> 0, Sign.Zero -> 1 end; } pub fnc main(): int { return classify(1); }","define enum P as Left -> on <= 0 Right -> on >= 1 end fnc classify(int x): int { return match<int> x over P.Left -> 42, P.Right -> 0 end; } pub fnc main(): int { return classify(0); }","define enum P as Small -> on 1..10 Alias -> P.Small end fnc classify(int x): int { return match<int> x over P.Alias -> 42, _ -> 0 end; } pub fnc main(): int { return classify(10); }","define enum P as Small -> on 1..10 end fnc classify(int x): int { return match<int> x over P.Small -> 0, _ -> 42 end; } pub fnc main(): int { return classify(11); }","define enum P as All -> on -9223372036854775808..9223372036854775807 end fnc classify(int x): int { return match<int> x over P.All -> 42 end; } pub fnc main(): int { return classify(0); }","define enum P as High -> on > 4294967296 end fnc classify(int x): int { return match<int> x over P.High -> 42, _ -> 0 end; } pub fnc main(): int { return classify(4294967297); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc poison(): int { stdio.println(\"unexpected arm\"); return 0; } fnc classify(int x): int { return match<int> x over Sign.Negative -> poison(), Sign.Zero -> 42, Sign.Positive -> poison() end; } pub fnc main(): int { return classify(0); }"]);
fail.push(...["define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, Sign.Positive -> 0 end; } pub fnc main(): int { return classify(5); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, Sign.Zero -> 42, Sign.Positive -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> on <= 0 B -> on >= 0 end fnc classify(int x): int { return match<int> x over P.A -> 42, P.B -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> on 1..10 B -> on 5 end fnc classify(int x): int { return match<int> x over P.A -> 42, P.B -> 0, _ -> 1 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> on 10..1 end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> on > 9223372036854775807 end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A -> on < -9223372036854775808 end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, is int -> 0 end; } pub fnc main(): int { return classify(5); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative when false -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> false, Sign.Zero -> 42, Sign.Positive -> 42 end; } pub fnc main(): int { return classify(5); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(bool x): int { return match<int> x over Sign.Negative -> 42, Sign.Zero -> 42, Sign.Positive -> 42 end; } pub fnc main(): int { return classify(true); }","define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> 42, in [1,2] -> 0, _ -> 1 end; } pub fnc main(): int { return classify(5); }"]);
// A division that would fail is not evaluated in a guard or arm that is not reached.
pass.push(
  program('7','in [0,1,2] when Integer.div_trunc(1, 0) eq 1 -> 0, on _ -> 42'),
  none+program('value()','Some(n) when Integer.div_trunc(1, n) eq 1 -> 0, Some() -> 1, None -> 42'),
  "define enum Sign as Negative -> on < 0 Zero -> on 0 Positive -> on > 0 end fnc classify(int x): int { return match<int> x over Sign.Negative -> Integer.div_trunc(1, 0), Sign.Zero -> 42, Sign.Positive -> Integer.div_trunc(1, 0) end; } pub fnc main(): int { return classify(0); }",
);
// Literal parameter range guest qualification.
pass.push(...["define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(1,10) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(10); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(1,10) -> 0, _ -> 42 end; } pub fnc main(): int { return classify(11); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Below(0) -> 42, P.Exactly(0) -> 0, P.Above(0) -> 1 end; } pub fnc main(): int { return classify(-9223372036854775808); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Below(0) -> 0, P.Exactly(0) -> 42, P.Above(0) -> 1 end; } pub fnc main(): int { return classify(0); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Below(0) -> 0, P.Exactly(0) -> 1, P.Above(0) -> 42 end; } pub fnc main(): int { return classify(9223372036854775807); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.AtMost(4294967296) -> 0, P.AtLeast(4294967297) -> 42 end; } pub fnc main(): int { return classify(4294967297); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(-9223372036854775808,9223372036854775807) -> 42 end; } pub fnc main(): int { return classify(0); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(5,5) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }"]);
fail.push(...["define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(10,1) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Below(-9223372036854775808) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Above(9223372036854775807) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.AtMost(0) -> 42, P.AtLeast(0) -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Below(0) -> 42, P.Above(0) -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(-9223372036854775808,9223372036854775807) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(1) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(1,2,3) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(x,5) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(true,5) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as Exactly(int x) -> on x Between(int lo, int hi) -> on lo..hi Below(int limit) -> on < limit Above(int limit) -> on > limit AtMost(int limit) -> on <= limit AtLeast(int limit) -> on >= limit end fnc classify(int x): int { return match<int> x over P.Between(1,9223372036854775808) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A(int x,int x) -> on x..x end fnc classify(int x): int { return match<int> x over P.A(5,7) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A(int x,int y) -> on y..x end fnc classify(int x): int { return match<int> x over P.A(5,7) -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }","define enum P as A(int x) -> on x B -> P.A end fnc classify(int x): int { return match<int> x over P.A -> 42, _ -> 0 end; } pub fnc main(): int { return classify(5); }"]);
// Match the JS and LLVM finite-descriptor budget and contiguous-token rules.
const matcher64 = [...Array.from({length:62},(_,i)=>String(i)), '-9223372036854775808','9223372036854775807'].map(v=>'x eq '+v).join(' || ');
for(const n of ['0','31','61','-9223372036854775808','9223372036854775807'])
  pass.push('const Pattern p = match |x| -> '+matcher64+'; fnc classify(int v): int { return match<int> v over p -> 42, _ -> 0 end; } pub fnc main(): int { return classify('+n+'); }');
pass.push('const Pattern p = match |x| -> '+matcher64+'; fnc classify(int v): int { return match<int> v over p -> 0, _ -> 42 end; } pub fnc main(): int { return classify(4294967296); }');
fail.push('const Pattern p = match |x| -> '+matcher64+' || x eq 62; pub fnc main(): int { return 42; }');
fail.push('const Pattern p = match |x| -> '+matcher64.slice(0,matcher64.lastIndexOf(' || '))+' || x eq 0'+'; pub fnc main(): int { return 42; }');
for(const op of ['| |','|\\n|','| // not a contiguous operator\\n |']){
  fail.push('const Pattern p = match |x| -> x eq 5 '+op+' x eq 7; pub fnc main(): int { return 42; }');
}
const dir = await mkdtemp(join(tmpdir(),'atto-in-'));
try {
  for (const [i, source] of [...pass,...fail].entries()) {
    const input = join(dir, i+'.atto'), output = join(dir, i+'.wasm');
    await writeFile(input,source);
    const built = spawnSync(attoc,[input,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ifError(built.error); assert.equal(built.signal,null);
    if (i < pass.length) {
      assert.equal(built.status,0,`positive case ${i}: ${source}\n${built.stderr}`);
      const bytes = await readFile(output);
      assert.ok(WebAssembly.validate(bytes));
      const module = new WebAssembly.Module(bytes);
      const trap = () => { throw Error('unexpected host call'); };
      const imports = {atto:{print_i64:trap,print_bool:trap,print_str:trap,print_newline:trap,print_f64:trap,actor_spawn:trap,actor_send:trap}};
      const guest = new WebAssembly.Instance(module,imports);
      assert.equal(guest.exports.main(),42n);
      assert.equal(guest.exports.panic_code.value,0);
    } else {
      assert.equal(built.status,1,`negative case ${i-pass.length}: ${source}\n${built.stderr}`);
      await assert.rejects(stat(output),{code:'ENOENT'});
    }
  }
} finally { await rm(dir,{recursive:true,force:true}); }
console.log('membership guest cases: '+pass.length+' positive, '+fail.length+' negative');
