// Executes native-compiled guests for the defer/recover/try/raise slice and
// checks exact observable traces against atto-spec
// language/defer-recover-unwind-v1.md "Mandatory conformance traces".
// Oracles are written from the specification, not captured from the compiler.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));

// Unbounded recursion: a panic (logical stack quota), never an ordinary error.
const DEEP = 'fnc deep(int n): int { return deep(n) + 1; }';
const STACK = 6;

const cases = [
  // Every proper prefix of a four-field capture constructor fails before
  // registration. Successful full construction is the nonvacuity control.
  ...Array.from({length:5},(_,fail)=>({
    name: "four-capture partial initialization prefix "+fail,
    src: `fnc capture(int n): int {
      stdio.println(n);
      if n eq ${fail} then raise Error("capture failure"); fi
      return n + 10;
    }
    pub fnc main(): int {
      recover |err, cursor| -> { stdio.println(err.message); return 42; };
      defer { stdio.println("prior"); };
      defer (|int a, int b, int c, int d| -> _ -> {
        stdio.println(a); stdio.println(b); stdio.println(c); stdio.println(d);
      })(capture(0),capture(1),capture(2),capture(3));
      return 7;
    }`,
    stdout: Array.from({length:Math.min(fail+1,4)},(_,i)=>i+"\n").join("")+
      (fail<4?"prior\ncapture failure\n":"10\n11\n12\n13\nprior\n"),
    value: fail<4?42n:7n,
  })),

  {
    name: "accepted inner recovery retires remaining inner handlers and resumes caller",
    src: "fnc inner(int n): int {\n  recover |err, cursor| -> { stdio.println(\"UNEXPECTED older\"); return 99; };\n  recover (|int v| -> |err, cursor| -> { stdio.println(v); return v; })(n);\n  defer { stdio.println(\"inner cleanup\"); };\n  raise Error(\"inner\");\n}\npub fnc main(): int {\n  defer { stdio.println(\"outer cleanup\"); };\n  const v = inner(20);\n  stdio.println(\"caller resumed\");\n  return v + inner(22);\n}",
    stdout: "inner cleanup\n20\ncaller resumed\ninner cleanup\n22\nouter cleanup\n", value: 42n,
  },
  {
    name: "outer catch suppresses both intermediate and inner recovery",
    src: "fnc inner(): int {\n  recover |err, cursor| -> { stdio.println(\"UNEXPECTED inner\"); return 99; };\n  defer { stdio.println(\"inner cleanup\"); };\n  throw Error(\"nested\");\n}\nfnc middle(): int {\n  recover |err, cursor| -> { stdio.println(\"UNEXPECTED middle\"); return 98; };\n  defer { stdio.println(\"middle cleanup\"); };\n  return inner();\n}\npub fnc main(): int {\n  defer { stdio.println(\"outer cleanup\"); };\n  try { return middle(); }\n  catch (Error e) { stdio.println(e.message); return 42; }\n}",
    stdout: "inner cleanup\nmiddle cleanup\nnested\nouter cleanup\n", value: 42n,
  },
  {
    name: "second factory argument fails without publishing new handler",
    src: "fnc first(): int { stdio.println(\"first argument\"); return 7; }\nfnc second(): int { stdio.println(\"second argument\"); raise Error(\"failed capture\"); }\npub fnc main(): int {\n  recover |err, cursor| -> { stdio.println(err.message); return 42; };\n  defer { stdio.println(\"prior cleanup\"); };\n  defer (|int a, int b| -> || -> { stdio.println(a + b); })(first(), second());\n  return 99;\n}",
    stdout: "first argument\nsecond argument\nprior cleanup\nfailed capture\n", value: 42n,
  },
  // Supported synchronous stage-scope cases from #935. The separate ordinary
  // throw delegation target still fails (see #935 and conformance #781).
  {
    name: 'pipeline early exit only drops committed registration slots',
    src: `fnc stage(bool early): int {
  defer || -> { stdio.println("first"); };
  if early then return 20; fi
  defer 22 |> (|int captured| -> || -> { stdio.println(captured); });
  return 22;
}
pub fnc main(): int {
  const a = true |> stage;
  stdio.println("between");
  const b = false |> stage;
  return a + b;
}`,
    stdout: "first\nbetween\n22\nfirst\n", value: 42n,
  },
  {
    name: 'stage and caller recovery retain separate captures after cleanup and raise bypasses catch',
    src: `fnc stage(int input): int {
  recover input |> (|int captured| -> |err, cursor| -> {
    stdio.println(captured);
    stdio.println(err.message);
    cursor.next();
  });
  defer { stdio.println("stage cleanup"); };
  raise Error("stage failure");
}
pub fnc main(): int {
  recover 42 |> (|int captured| -> |err, cursor| -> {
    stdio.println(captured);
    stdio.println(err.message);
    return captured;
  });
  defer { stdio.println("caller cleanup"); };
  try { return 7 |> stage; }
  catch (Error e) { stdio.println("UNEXPECTED catch"); return 99; }
}`,
    // Raise bypasses catches: unwind and recover in the stage before delegation
    // to the caller; caller cleanup must not run before stage recovery.
    stdout: "stage cleanup\n7\nstage failure\ncaller cleanup\n42\nstage failure\n", value: 42n,
  },
  {
    name: 'stage pending return is immutable across finally and defer before caller resumes',
    src: `fnc stage(int input): int {
  let int selected = input;
  defer { stdio.println("stage defer"); };
  recover |err, cursor| -> { stdio.println("UNEXPECTED recovery"); return 99; };
  try { return selected; }
  finally { set selected <- 99; stdio.println("stage finally"); }
}
pub fnc main(): int {
  defer { stdio.println("caller defer"); };
  const result = 42 |> stage;
  stdio.println(result);
  return result;
}`,
    stdout: "stage finally\nstage defer\n42\ncaller defer\n", value: 42n,
  },
  {
    name: 'outer caller catch outranks pipeline-stage recovery',
    src: `fnc stage(int x): int throws(Error) {
      recover |err, cursor| -> { stdio.println("UNEXPECTED stage recovery"); return 99; };
      defer { stdio.println("stage cleanup"); };
      throw Error("pipeline error");
    }
    pub fnc main(): int {
      try { return 5 |> stage; }
      catch (Error e) { stdio.println(e.message); return 42; }
      finally { stdio.println("caller finally"); }
    }`,
    stdout: 'stage cleanup\npipeline error\ncaller finally\n', value: 42n,
  },
  {
    name: 'function pipeline defer belongs to the invoked stage, never its caller',
    src: `fnc stage(int x): int {
      defer { stdio.println("stage cleanup"); };
      stdio.println("stage body");
      return x + 1;
    }
    pub fnc main(): int {
      defer { stdio.println("caller cleanup"); };
      const result = 41 |> stage;
      stdio.println("caller resumes");
      return result;
    }`,
    stdout: 'stage body\nstage cleanup\ncaller resumes\ncaller cleanup\n', value: 42n,
  },
  {
    name: 'normal stage exit retires recovery before subsequent caller raise',
    src: `fnc stage(int x): int {
      recover |err, cursor| -> { stdio.println("UNEXPECTED stage recovery"); return 99; };
      defer { stdio.println("stage cleanup"); };
      return x;
    }
    pub fnc main(): int {
      recover |err, cursor| -> { stdio.println(err.message); return 42; };
      const result = 5 |> stage;
      stdio.println(result);
      raise Error("caller error");
    }`,
    stdout: 'stage cleanup\n5\ncaller error\n', value: 42n,
  },
  {
    name: 'prefix factory registers in caller only after invoked stage has exited',
    src: `fnc stage(int x): int {
      defer { stdio.println("stage cleanup"); };
      return x + 1;
    }
    pub fnc main(): int {
      defer 40 |> stage |> (|int x| -> || -> { stdio.println(x); });
      stdio.println("caller resumes");
      return 42;
    }`,
    stdout: 'stage cleanup\ncaller resumes\n41\n', value: 42n,
  },


  ...[
    ['keyword-parenthesized', 'defer seed() |> (|int x| -> || -> { stdio.println(x); });', 'recover 42 |> (|int x| -> |err, context| -> { stdio.println(err.message); return x; });'],
    ['keyword-bare', 'defer seed() |> |int x| -> || -> { stdio.println(x); };', 'recover 42 |> |int x| -> |err, context| -> { stdio.println(err.message); return x; };'],
  ].map(([name, defer, recover]) => ({
    name: 'prefix spelling equivalence: ' + name,
    src: `fnc seed(): int { stdio.println("seed"); return 5; }
      pub fnc main(): int {
        ${recover}
        ${defer}
        defer { stdio.println("last"); };
        stdio.println("body");
        raise Error("original");
      }`,
    stdout: 'seed\nbody\nlast\n5\noriginal\n', value: 42n,
  })),
  {
    name: 'prefix capture fails before registration',
    src: `fnc seed(): int { raise Error("capture"); }
      pub fnc main(): int {
        recover 42 |> |int x| -> |err, context| -> {
          stdio.println(err.message); return x;
        };
        defer { stdio.println("prior"); };
        defer seed() |> |int x| -> || -> { stdio.println("UNEXPECTED"); };
        return 99;
      }`,
    stdout: 'prior\ncapture\n', value: 42n,
  },
  {
    name: 'prefix recover is not invoked on normal exit',
    src: `pub fnc main(): int {
      recover 42 |> |int x| -> |err, context| -> {
        stdio.println("UNEXPECTED"); return x;
      };
      defer 5 |> |int x| -> || -> { stdio.println(x); };
      return 7;
    }`,
    stdout: '5\n', value: 7n,
  },

  {
    name: 'chained cleanup pipeline stages evaluate left to right once and defer only the callback',
    src: `fnc seed(): int { stdio.println("seed"); return 5; }
      fnc extra(): int { stdio.println("extra"); return 2; }
      fnc plus(int a, int b): int { stdio.println("plus"); return a + b; }
      fnc twice(int x): int { stdio.println("twice"); return x * 2; }
      pub fnc main(): int {
        defer seed() |> plus(extra()) |> twice |> (|int x| -> || -> { stdio.println(x); });
        stdio.println("body");
        return 42;
      }`,
    stdout: 'seed\nextra\nplus\ntwice\nbody\n14\n', value: 42n,
  },
  {
    name: 'failed intermediate stage leaves prior cleanup and recovery intact',
    src: `fnc fail(int n): int { raise Error("intermediate"); }
      pub fnc main(): int {
        recover 42 |> (|int n| -> |err, cursor| -> { stdio.println(err.message); return n; });
        defer { stdio.println("prior"); };
        defer 5 |> fail |> (|int x| -> || -> { stdio.println("UNEXPECTED"); });
        return 99;
      }`,
    stdout: 'prior\nintermediate\n', value: 42n,
  },
  {
    name: 'direct defer pipeline captures once at registration and executes LIFO',
    src: `fnc seed(): int { stdio.println("seed"); return 5; }
      pub fnc main(): int {
        let int current = 7;
        defer seed() |> (|int x| -> || -> { stdio.println(x); });
        defer (current, "tuple") |> (|int x, string msg| -> _ -> {
          stdio.println(msg); stdio.println(x);
        });
        set current <- 9;
        stdio.println("body");
        return current;
      }`,
    stdout: 'seed\nbody\ntuple\n7\n5\n', value: 9n,
  },
  {
    name: 'recover pipeline binds fallback now and runs only on unwind',
    src: `fnc seed(): int { stdio.println("seed"); return 42; }
      pub fnc main(): int {
        recover seed() |> (|int fallback| -> |ErrorView err, RecoveryCursor cursor| -> {
          stdio.println(err.message); return fallback;
        });
        defer 5 |> (|int x| -> || -> { stdio.println(x); });
        stdio.println("body");
        raise Error("original");
      }`,
    stdout: 'seed\nbody\n5\noriginal\n', value: 42n,
  },
  {
    name: 'pipeline capture failure cannot install a partial registration',
    src: `fnc fail_capture(): int { raise Error("capture failed"); }
      pub fnc main(): int {
        recover 61 |> (|int fallback| -> |err, cursor| -> {
          stdio.println(err.message); return fallback;
        });
        defer { stdio.println("prior cleanup"); };
        defer fail_capture() |> (|int x| -> || -> { stdio.println("UNEXPECTED"); });
        return 99;
      }`,
    stdout: 'prior cleanup\ncapture failed\n', value: 61n,
  },


  {
    name: 'canonical throw bang typed Error reaches catch and finally',
    src: `fnc fail(): int throws(Error) { throw! Error("bang throw"); }
      pub fnc main(): int {
        try { return fail(); }
        catch (Error e) { stdio.println("caught bang"); return 7; }
        finally { stdio.println("finally"); }
      }`,
    stdout: 'caught bang\nfinally\n', value: 7n,
  },
  {
    name: 'canonical raise bang bypasses catch and reaches recover',
    src: `fnc fail(): int raises(Error) { raise! Error("bang raise"); }
      fnc f(): int {
        recover |err, cursor| -> {
          stdio.println(err.message);
          return 9;
        };
        try { return fail(); }
        catch (Error e) { stdio.println("UNEXPECTED catch"); return -1; }
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'bang raise\n', value: 9n,
  },
  {
    name: 'braceless direct call delays operands; bound factory evaluates once at registration',
    src: `fnc seed(): int { stdio.println("factory"); return 5; }
      fnc later(): int { stdio.println("operand"); return 2; }
      fnc cleanup(int n): void { stdio.println(n); }
      pub fnc main(): int {
        defer cleanup(later());
        defer (|int value| -> || -> { stdio.println(value); })(seed());
        defer stdio.println("last");
        stdio.println("body");
        return 42;
      }`,
    stdout: 'factory\nbody\nlast\n5\noperand\n2\n', value: 42n,
  },
  {
    name: 'fallible cleanup result is not silently discarded',
    src: `fnc cleanup(): Result<int,string> { return Ok(42); }
      pub fnc main(): int { defer cleanup(); return 40; }`,
    reject: 'E_UNWIND_EFFECT',
  },
  {
    name: 'unlowered await in braceless cleanup emits no artifact',
    src: `pub fnc main(): int { defer await 42; return 40; }`,
    reject: 'E_SUSPEND',
  },



  {
    name: 'annotated caught throw is safe in defer and preserves normal result',
    src: `fnc fail(): int throws(Error) { throw Error("inner"); }
      fnc safe(): int raises(Error) {
        try { return fail(); }
        catch (Error e) { stdio.println("handled"); return 9; }
      }
      fnc f(): int {
        defer { stdio.println(safe()); };
        return 35;
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'handled\n9\n', value: 35n,
  },
  {
    name: 'dead throw after terminal return cannot poison cleanup effect',
    src: `fnc safe(): int raises(Error) {
        return 8;
        throw Error("unreachable");
      }
      fnc f(): int {
        defer { stdio.println(safe()); };
        return 36;
      }
      pub fnc main(): int { return f(); }`,
    stdout: '8\n', value: 36n,
  },
  {
    name: 'catch body with no possible ordinary throw is unreachable',
    src: `fnc safe(): int raises(Error) {
        try { return 12; }
        catch (Error e) { throw Error("never"); }
      }
      fnc f(): int {
        defer { stdio.println(safe()); };
        return 37;
      }
      pub fnc main(): int { return f(); }`,
    stdout: '12\n', value: 37n,
  },
  {
    name: 'defer accepts a callee whose ordinary throw is caught locally',
    src: `fnc fail(): int { throw Error("inner"); }
      fnc safe(): int {
        try { return fail(); }
        catch (Error e) { stdio.println("handled"); return 9; }
      }
      fnc f(): int {
        defer { stdio.println(safe()); };
        return 30;
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'handled\n9\n', value: 30n,
  },
  {
    name: 'defer accepts a transitive call whose throw is wrapped in trap',
    src: `fnc fail(): int { throw Error("inner"); }
      fnc safe(): int {
        val Result<int, Error> caught = trap fail();
        stdio.println("trapped");
        return 8;
      }
      fnc helper(): int { return safe() + 1; }
      fnc f(): int {
        defer { stdio.println(helper()); };
        return 31;
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'trapped\n9\n', value: 31n,
  },
  {
    name: 'finally accepts locally caught transitive throw',
    src: `fnc fail(): int { throw Error("inner"); }
      fnc safe(): int {
        try { return fail(); }
        catch (Error e) { return 12; }
      }
      fnc f(): int {
        try { return 32; }
        finally { stdio.println(safe()); }
      }
      pub fnc main(): int { return f(); }`,
    stdout: '12\n', value: 32n,
  },
  {
    name: 'recovery handler may call a function with internally handled throw',
    src: `fnc fail(): int { throw Error("inner"); }
      fnc safe(): int {
        try { return fail(); }
        catch (Error e) { stdio.println("safe catch"); return 17; }
      }
      fnc f(): int {
        recover |err, cursor| -> {
          stdio.println(err.message);
          return safe();
        };
        raise Error("outer original");
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'outer original\nsafe catch\n', value: 17n,
  },
  {
    name: 'an unhandled ordinary throw reaches recovery with is_raise false',
    src: `fnc fail(): int { throw Error("ordinary"); }
      fnc f(): int {
        recover |err, cursor| -> {
          stdio.println(err.message);
          stdio.println(err.is_raise);
          return 44;
        };
        return fail();
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'ordinary\nfalse\n', value: 44n,
  },
  {
    name: 'failed defer factory capture does not register half-initialized cleanup',
    src: `fnc fail_capture(): int { raise Error("capture failed"); }
      fnc f(): int {
        recover |err, cursor| -> {
          stdio.println(err.message);
          return 61;
        };
        defer { stdio.println("prior cleanup"); };
        defer (|int value| -> _ -> { stdio.println("UNEXPECTED cleanup"); })(fail_capture());
        return 99;
      }
      pub fnc main(): int { return f(); }`,
    stdout: 'prior cleanup\ncapture failed\n', value: 61n,
  },
  {
    name: 'safe transitive user calls in defer retain correct return snapshot',
    src: `fnc one(int n): int { return n + 1; }
      fnc two(int n): int { return one(n) + 1; }
      fnc f(): int {
        defer (|int value| -> _ -> { stdio.println(two(value)); })(5);
        return 31;
      }
      pub fnc main(): int { return f(); }`,
    stdout: '7\n', value: 31n,
  },
  {
    name: 'all three ordinary defer spellings execute LIFO exactly once',
    src: `fnc f(): int {
      defer { stdio.println("block"); };
      defer _ -> { stdio.println("underscore"); };
      defer || -> { stdio.println("lambda"); };
      return 12;
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'lambda\nunderscore\nblock\n', value: 12n,
  },
  {
    name: 'defer factory captures a scalar once at registration, before mutation',
    src: `fnc capture(): int { stdio.println("evaluate"); return 7; }
    fnc f(): int {
      let int current = 1;
      defer (|int value| -> _ -> { stdio.println(value); })(capture());
      set current <- 99;
      stdio.println("body");
      return current;
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'evaluate\nbody\n7\n', value: 99n,
  },
  {
    name: 'canonical recover exposes the original raise message and kind',
    src: `fnc fail(): int raises(Error) { raise Error("the original error"); }
    fnc f(): int {
      recover |ErrorView err, RecoveryCursor cursor| -> {
        stdio.println(err.message);
        stdio.println(err.is_raise);
        return 23;
      };
      defer { stdio.println("cleanup"); };
      return fail();
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'cleanup\nthe original error\ntrue\n', value: 23n,
  },
  {
    name: 'recover delegation sees unchanged error and honors LIFO',
    src: `fnc f(): int {
      recover |original, cursor| -> {
        stdio.println(original.message);
        stdio.println(original.is_raise);
        return 31;
      };
      recover |err, next| -> {
        stdio.println(err.message);
        next.next();
      };
      raise Error("same error");
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'same error\nsame error\ntrue\n', value: 31n,
  },
  {
    name: 'normal return runs two defers LIFO after snapshotting the value',
    src: `fnc f(): int {
      let int x = 4;
      defer || -> { stdio.println("A"); };
      defer || -> { stdio.println("B"); };
      stdio.println("body");
      return x;
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'body\nB\nA\n', value: 4n,
  },
  {
    name: 'a defer registered after an early return never runs',
    src: `fnc f(bool early): int {
      defer || -> { stdio.println("first"); };
      if early then return 1; fi
      defer || -> { stdio.println("second"); };
      return 2;
    }
    pub fnc main(): int { return f(true) * 10 + f(false); }`,
    stdout: 'first\nsecond\nfirst\n', value: 12n,
  },
  {
    name: 'nested finally blocks run inner to outer on return; value is a snapshot',
    src: `fnc f(): int {
      let int x = 1;
      try {
        try { return x; } finally { stdio.println("inner"); set x <- 50; }
      } finally { stdio.println("outer"); }
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'inner\nouter\n', value: 1n,
  },
  {
    name: 'finally inside a loop runs once per iteration',
    src: `pub fnc main(): int {
      let int total = 0;
      for (let i = 0; i < 3; i++) do
        try { total += i; } finally { stdio.println(i); }
      done
      return total;
    }`,
    stdout: '0\n1\n2\n', value: 3n,
  },
  {
    name: 'raise inside try/catch: finally, cleanup, recover; never catch',
    src: `fnc fail(): int raises(Error) { raise new Error("r"); }
    fnc f(): int {
      recover (|int v| -> |err, c| -> { stdio.println("recover"); return v; })(9);
      defer || -> { stdio.println("cleanup"); };
      try { return fail(); } catch (Error e) { return -1; } finally { stdio.println("finally"); }
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'finally\ncleanup\nrecover\n', value: 9n,
  },
  {
    name: 'throw handled locally: catch, finally, cleanup; never recover',
    src: `fnc t(): int throws(Error) { throw new Error("t"); }
    fnc f(): int {
      recover (|int v| -> |err, c| -> { stdio.println("UNEXPECTED"); return v; })(9);
      defer || -> { stdio.println("cleanup"); };
      try { return t(); } catch (Error e) { stdio.println("catch"); return 21; } finally { stdio.println("finally"); }
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'catch\nfinally\ncleanup\n', value: 21n,
  },
  {
    name: 'throw from a callee with recover is handled by the outer caller catch',
    src: `fnc callee(): int throws(Error) {
      recover (|int v| -> |err, c| -> { stdio.println("UNEXPECTED"); return v; })(-10);
      defer || -> { stdio.println("callee defer"); };
      throw Error("x");
    }
    pub fnc main(): int {
      try { return callee(); } catch (Error e) { stdio.println("caller catch"); return 21; }
      finally { stdio.println("caller finally"); }
    }`,
    stdout: 'callee defer\ncaller catch\ncaller finally\n', value: 21n,
  },
  {
    name: 'a caller-side trap also outranks a callee recover',
    src: `fnc callee(): int {
      recover (|int v| -> |err, c| -> { stdio.println("UNEXPECTED"); return v; })(-1);
      throw Error("x");
    }
    pub fnc main(): int {
      val Result<int, Error> r = trap callee();
      match r over
        on Ok(v) -> { stdio.println(v); }
        on Err(problem) -> { stdio.println("trap won"); }
      end
      return 3;
    }`,
    stdout: 'trap won\n', value: 3n,
  },
  {
    name: 'throw through nested calls: inner defers, outer defers, then recover',
    src: `fnc inner(): int { defer || -> { stdio.println("inner"); }; throw Error("x"); }
    fnc mid(): int { defer || -> { stdio.println("mid"); }; return inner(); }
    fnc top(): int {
      recover (|int v| -> |err, c| -> { stdio.println("recover"); return v; })(11);
      return mid();
    }
    pub fnc main(): int { return top() + top(); }`,
    stdout: 'inner\nmid\nrecover\ninner\nmid\nrecover\n', value: 22n,
  },
  {
    name: 'recovery delegates: newest c.next(), older recover sees it once',
    src: `fnc fail(): int raises(Error) { raise new Error("r"); }
    fnc f(): int {
      recover (|int v| -> |err, c| -> { stdio.println("older"); return v; })(5);
      recover (|string s| -> |err, c| -> { stdio.println(s); c.next(); })("newest");
      return fail();
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'newest\nolder\n', value: 5n,
  },
  {
    name: 'all callbacks decline: original failure escapes after cleanup',
    src: `fnc f(): int {
      recover (|string s| -> |err, c| -> { stdio.println(s); c.next(); })("declined");
      defer || -> { stdio.println("cleanup"); };
      raise Error("escapes");
    }
    pub fnc main(): int { return f(); }`,
    stdout: 'cleanup\ndeclined\n', escapes: true,
  },
  {
    name: 'catch-only raise bypass followed by independent ordinary recovery',
    src: `fnc escalate(): int raises(Error) {
      try { raise Error("escalated"); }
      catch (Error e) { stdio.println("UNEXPECTED catch"); return 0; }
    }
    fnc recover_raise(): int {
      recover |err, c| -> { stdio.println(err.message); return 22; };
      return escalate();
    }
    fnc recover_throw(): int {
      recover |err, c| -> { stdio.println(err.message); return 32; };
      throw Error("later");
    }
    pub fnc main(): int { return recover_raise() + recover_throw(); }`,
    stdout: 'escalated\nlater\n', value: 54n,
  },
  {
    name: 'raise bypasses trap, followed by independent ordinary recovery',
    src: `fnc escalate(): int raises(Error) { raise Error("raised through trap"); }
    fnc trapped(): int raises(Error) {
      val Result<int, Error> r = trap escalate();
      stdio.println("UNEXPECTED trap returned");
      return 0;
    }
    fnc recover_raise(): int {
      recover |err, c| -> { stdio.println(err.message); return 20; };
      return trapped();
    }
    fnc recover_throw(): int {
      recover |err, c| -> { stdio.println(err.message); return 22; };
      throw Error("later");
    }
    pub fnc main(): int { return recover_raise() + recover_throw(); }`,
    stdout: 'raised through trap\nlater\n', value: 42n,
  },
  {
    name: 'rethrow keeps outer caught payload across nested catches',
    src: `pub fnc main(): int {
      try {
        try { throw Error("original"); }
        catch (Error original) {
          stdio.println(original.message);
          try { throw Error("inner"); }
          catch (Error inner) { stdio.println(inner.message); }
          throw original;
        }
      } catch (Error outer) { stdio.println(outer.message); return 42; }
    }`,
    stdout: 'original\ninner\noriginal\n', value: 42n,
  },
  {
    name: 'caught rethrow runs finally before outer ordinary handler',
    src: `pub fnc main(): int {
      try {
        try { throw Error("original"); }
        catch (Error original) { throw original; }
        finally { stdio.println("cleanup"); }
      } catch (Error outer) { stdio.println(outer.message); return 42; }
    }`,
    stdout: 'cleanup\noriginal\n', value: 42n,
  },
  {
    name: 'same-message errors are distinct and rethrow preserves identity',
    src: `pub fnc main(): int {
      try { throw Error("same"); }
      catch (Error first) {
        stdio.println(first.is_same_instance(first));
        try { throw Error("same"); }
        catch (Error other) { stdio.println(first.is_same_instance(other)); }
        try { throw first; }
        catch (Error again) {
          stdio.println(first.is_same_instance(again));
          stdio.println(again.message);
        }
        return 42;
      }
    }`,
    stdout: 'true\nfalse\ntrue\nsame\n', value: 42n,
  },
  {
    name: 'error message evaluated exactly once before construction',
    src: `fnc message(): string {
      stdio.println("once");
      return "constructed";
    }
    pub fnc main(): int {
      try { throw Error(message()); }
      catch (Error caught) { stdio.println(caught.message); return 42; }
    }`,
    stdout: 'once\nconstructed\n', value: 42n,
  },
  {
    name: 'immutable Error local preserves identity across throw and catch',
    src: `pub fnc main(): int {
      val Error first = Error("same");
      val Error second = new Error("same");
      stdio.println(first.message);
      stdio.println(first.is_same_instance(second));
      try { throw first; }
      catch (Error caught) {
        stdio.println(first.is_same_instance(caught));
        return 42;
      }
    }`,
    stdout: 'same\nfalse\ntrue\n', value: 42n,
  },
  {
    name: 'sequential affine Error take preserves identity',
    src: `pub fnc main(): int {
      val Error a = Error("original");
      val Error b = take! a;
      val Error c = take! b;
      stdio.println(c.message);
      try { throw c; }
      catch (Error err) { stdio.println(c.is_same_instance(err)); return 42; }
    }`,
    stdout: 'original\ntrue\n', value: 42n,
  },
  {
    name: 'raise is never matched by catch',
    src: `pub fnc main(): int {
      try { raise Error("escalated"); } catch (Error e) { return 1; }
    }`,
    stdout: '', escapes: true,
  },
  // atto-spec ch.25 (receive-invocation stacks) item 9: raise and panic both
  // run defers before escalating; panic never reaches catch, trap or recover.
  // The panic used here is logical stack exhaustion. Failed arithmetic is an
  // ordinary throw (decisions/2026-12-22-arithmetic.md) and becomes a panic
  // only by escaping a cleanup; see arithmetic-errors-guest.test.mjs.
  {
    name: 'panic runs finally and defers but bypasses catch and recover',
    src: `${DEEP}
    fnc f(int n): int {
      recover (|int v| -> |err, c| -> { stdio.println("UNEXPECTED recover"); return v; })(7);
      defer || -> { stdio.println("defer"); };
      try { return deep(n); } catch (Error e) { stdio.println("UNEXPECTED catch"); return -1; }
      finally { stdio.println("finally"); }
    }
    pub fnc main(): int { return f(1); }`,
    stdout: 'finally\ndefer\n', panic: STACK,
  },
  {
    name: 'panic unwinds every frame LIFO then traps with its code',
    src: `${DEEP}
    fnc inner(int d): int {
      defer { stdio.println("inner"); };
      return deep(d);
    }
    fnc middle(int d): int {
      defer { stdio.println("middle"); };
      return inner(d);
    }
    pub fnc main(): int {
      defer { stdio.println("outer"); };
      try { return middle(1); } catch (Error e) { stdio.println("UNEXPECTED catch"); return 1; }
    }`,
    stdout: 'inner\nmiddle\nouter\n', panic: STACK,
  },
  ...['return deep(1);', 'return big * big;', 'raise Error("failed");'].map(exit => ({
    name: 'panic priority across failing finally after ' + exit,
    src: `${DEEP}
      fnc outer(int big): int {
        defer { stdio.println("older"); };
        try { ${exit} }
        finally { stdio.println("finally"); stdio.println(1 <<< big); }
      }
      pub fnc main(): int { return outer(4611686018427387904); }`,
    stdout: 'finally\nolder\n', panic: exit.includes('deep') ? STACK : 8,
  })),
  ...['return 42;', 'return deep(1);', 'return big * big;', 'raise Error("failed");'].map(exit => ({
    name: 'panicking cleanup preserves older defers after ' + exit,
    src: `${DEEP}
      fnc boom(int n): void { stdio.println(1 <<< n); }
      fnc outer(int big): int {
        recover |err, cursor| -> { stdio.println("UNEXPECTED recover"); return 0; };
        defer { stdio.println("older"); };
        defer boom(64);
        defer { stdio.println("newer"); };
        ${exit}
      }
      pub fnc main(): int { return outer(4611686018427387904); }`,
    stdout: 'newer\nolder\n', panic: exit.includes('deep') ? STACK : 8,
  })),
  {
    name: 'no panic: cleanup module keeps ordinary results',
    src: `fnc f(int a): int { defer { stdio.println("d"); }; return a * 2; }
    pub fnc main(): int { return f(21); }`,
    stdout: 'd\n', value: 42n,
  },
];

function runGuest(bytes) {
  assert.ok(WebAssembly.validate(bytes), 'invalid guest');
  const module = new WebAssembly.Module(bytes);
  for (const imp of WebAssembly.Module.imports(module)) {
    assert.equal(imp.module, 'atto');
    assert.ok(['print_i64', 'print_bool', 'print_str', 'print_newline', 'print_f64'].includes(imp.name),
      'unexpected host import ' + imp.name);
  }
  let memory;
  let stdout = '';
  const dec = new TextDecoder();
  const instance = new WebAssembly.Instance(module, { atto: {
    print_i64: v => { stdout += String(v); },
    print_bool: v => { stdout += v ? 'true' : 'false'; },
    print_f64: v => { stdout += String(v); },
    print_str: (p, n) => { stdout += dec.decode(new Uint8Array(memory.buffer, p, n)); },
    print_newline: () => { stdout += '\n'; },
  } });
  memory = instance.exports.memory;
  try {
    return { value: instance.exports.main(), stdout, panic: instance.exports.panic_code.value };
  } catch (error) {
    return { error, stdout, panic: instance.exports.panic_code.value };
  }
}

const work = await mkdtemp(join(tmpdir(), 'atto-unwind-'));
try {

    // Owner-confirmed spec #391 retracts input-first syntax. Preserve explicit
    // no-artifact checks in the real compiler lane; the migrated positive
    // cases above still exercise capture failure, LIFO, and recovery.
    for (const [i, source] of [
      'pub fnc main(): int { 5 |> defer |int x| -> || -> { stdio.println(x); }; return 42; }',
      'pub fnc main(): int { 42 |> recover |int x| -> |err, context| -> { return x; }; raise Error("original"); }',
      'pub fnc main(): int { return 42 |> recover |int x| -> |err, context| -> { return x; }; }',
    ].entries()) {
      const src = join(work, `denied${i}.atto`), out = join(work, `denied${i}.wasm`);
      await writeFile(src, source);
      const built = spawnSync(attoc, [src, '-o', out], {encoding:'utf8',timeout:30_000});
      assert.ifError(built.error); assert.equal(built.signal,null);
      assert.equal(built.status,1,built.stderr);
      assert.match(built.stderr,/E_SYNTAX/);
      await assert.rejects(readFile(out), {code:'ENOENT'});
      console.log('PASS unwind denial:', i);
    }
  for (const [i, c] of cases.entries()) {
    const src = join(work, `case${i}.atto`);
    const out = join(work, `case${i}.wasm`);
    await writeFile(src, c.src);
    const built = spawnSync(attoc, [src, '-o', out], { encoding: 'utf8', timeout: 30_000 });
    if (c.reject) {
      // Fail-closed cases: a diagnostic with the expected code and no artifact.
      assert.notEqual(built.status, 0, c.name + ': unexpectedly compiled');
      assert.ok(built.stderr.includes(c.reject), c.name + ': expected ' + c.reject + ', got ' + built.stderr);
      assert.ok(!existsSync(out), c.name + ': rejected source published an artifact');
      console.log('PASS unwind guest:', c.name);
      continue;
    }
    assert.equal(built.status, 0, c.name + ': attoc failed: ' + built.stderr);
    const r = runGuest(await readFile(out));
    assert.equal(r.stdout, c.stdout, c.name + ': stdout');
    if (c.escapes) {
      // A Wasm exception carrying a private tag: never an engine trap or panic.
      assert.ok(r.error instanceof WebAssembly.Exception, c.name + ': expected escaping guest failure, got ' + r.error);
      assert.equal(r.panic, 0, c.name + ': failure must not be relabelled a panic');
    } else if (c.panic) {
      assert.ok(r.error instanceof WebAssembly.RuntimeError, c.name + ': expected engine trap');
      assert.equal(r.panic, c.panic, c.name + ': panic code');
    } else {
      assert.ok(!r.error, c.name + ': unexpected failure ' + r.error);
      assert.equal(r.value, c.value, c.name + ': return value');
      assert.equal(r.panic, 0, c.name + ': unexpected panic');
    }
    console.log('PASS unwind guest:', c.name);
  }
} finally {
  await rm(work, { recursive: true, force: true });
}
