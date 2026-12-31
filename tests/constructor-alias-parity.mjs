// Real native attoc, two emitted guest formats. Missing tools and artifacts fail.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const compiler = resolve(process.env.ATTOC ?? 'target/debug/attoc');
const tmp = mkdtempSync(join(tmpdir(), 'atto-constructor-alias-'));
const decl = `define enum Capability as
    Stripped
    Dynamic
end
define enum OtherCapability as
    Stripped
    Dynamic
end
define class Controller as
    pub final Capability capability;
    pub let int count = 40;
    constructor(Capability initial) { self.capability = initial; }
end
`;
// The ESM target admits scalar class fields but not enums yet.
const scalar = `define class Counter as
    pub final int step;
    pub let int count = 40;
    constructor(int initial) { self.step = initial; }
end
`;
const forms = ['new Controller', 'Controller.new', 'Controller.make', 'Controller'];
const program = body => decl + 'pub fnc main(): int {\n' + body + '\n}\n';
let accepted = 0, rejected = 0;
try {
  for (let i = 0; i < forms.length; i++) {
    const form = forms[i];
    const cases = [
      ['positive', program(`let a = ${form}(Capability.Dynamic);
        let b = ${form}(Capability.Stripped);
        a.count = a.count + 2;
        if a.capability neq Capability.Dynamic then return 0; fi
        if b.capability neq Capability.Stripped then return 0; fi
        if b.count neq 40 then return 0; fi
        return a.count;`), null, 'E_JS_UNSUPPORTED'],
      ['scalar', scalar + `pub fnc main(): int {
        let a = ${form.replace('Controller', 'Counter')}(2);
        a.count = a.count + a.step;
        return a.count;
      }\n`, null],
      ['arity', program(`val a = ${form}(); return 0;`), 'E_ARITY'],
      ['enum', program(`val a = ${form}(OtherCapability.Dynamic); return 0;`), 'E_TYPE'],
      ['live-loan', program(`let a = ${form}(Capability.Dynamic);
        val r = borrow! a; a.count = 42; return r.count;`), 'E_BORROW'],
    ];
    for (const [kind, source, code, jsCode = code] of cases) {
      const input = join(tmp, `${i}-${kind}.atto`);
      writeFileSync(input, source);
      for (const [mode, flags, extension] of [['wasm', [], 'wasm'], ['js', ['--emit=js'], 'mjs']]) {
        const label = `${i}/${kind}/${mode}`;
        const expected = mode === 'js' ? jsCode : code;
        const out = join(tmp, `${i}-${kind}.${extension}`);
        assert.equal(existsSync(out), false, label);
        const result = spawnSync(compiler, [...flags, input, '-o', out], { encoding: 'utf8', timeout: 30000 });
        assert.ifError(result.error);
        assert.equal(result.signal, null, label);
        assert.ok(Number.isInteger(result.status), label);
        if (expected) {
          assert.notEqual(result.status, 0, label);
          assert.equal(existsSync(out), false, label);
          assert.ok((result.stderr.match(/\bE_[A-Z0-9_]+\b/g) ?? []).includes(expected), label + ': ' + result.stderr);
          rejected++;
          continue;
        }
        assert.equal(result.status, 0, label + ': ' + result.stderr);
        assert.ok(existsSync(out), label);
        let exports;
        if (mode === 'wasm') {
          const bytes = readFileSync(out);
          assert.ok(WebAssembly.validate(bytes), label);
          exports = new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
        } else {
          exports = (await import(pathToFileURL(out).href)).instantiate().exports;
        }
        for (let repeat = 0; repeat < 2; repeat++) {
          assert.equal(exports.main(), 42n, label);
          assert.equal(exports.panic_code.value, 0, label);
        }
        accepted++;
      }
    }
  }
  assert.equal(accepted, 12);
  assert.equal(rejected, 28);
  console.log('CONSTRUCTOR_ALIAS_GUESTS_EXECUTED', accepted, 'REJECTIONS', rejected);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
