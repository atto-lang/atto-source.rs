// node namespace-access.mjs ATTOC: files of one namespace use each other's names.
// Rules: atto-spec decisions/2026-12-31-folder-namespaces.md and
// decisions/2026-12-31-same-namespace-access.md.
import { execFile } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const attoc = process.argv[2];
const only = process.argv[3];
const top = realpathSync(mkdtempSync(join(tmpdir(), 'atto-namespaces-')));
const cases = [];
/** `want` is the number that main returns, or parts of the error. */
const add = (id, want, main, files = {}, more = {}) => cases.push({ id, want, files: { 'src/main.atto': main, ...files }, ...more });
const main = (body, before = '') => `${before}pub fnc main(): int { ${body} }\n`;
const twice = 'fnc twice(int n): int { return n * 2; }\n';
const call = main('return twice(21);');

// 1. Without an import.
const shared = `${twice}
define class Square as
  pub let int side = 6;
  pub fnc area(): int { return self.side * self.side; }
end
define module m as pub fnc seven(): int { return 7; } end
`;
add('a function', 42, call, { 'src/a.atto': twice });
add('a generic function', 7, main('return same<int>(7);'), { 'src/a.atto': 'fnc same<T>(T value): T { return value; }\n' });
add('a class', 36, main('val q = new Square(); return q.area();'), { 'src/a.atto': shared });
add('a module among other names', 7, main('return m.seven();'), { 'src/a.atto': shared });
add('a file that is one module', 7, main('return m.seven();'), { 'src/a.atto': 'define module m as pub fnc seven(): int { return 7; } end\n' });
add('a public name needs no import either', 42, call, { 'src/a.atto': `pub ${twice}` });
add('three files that use each other', 12, main('return b(1);', 'fnc base(int n): int { return n + 10; }\n'), {
  'src/b.atto': 'fnc b(int n): int { return c(n) + 1; }\n', 'src/c.atto': 'fnc c(int n): int { return base(n); }\n',
  // Another program of the folder, and a file that nothing needs.
  'src/other.atto': 'pub fnc main(): int { return 0; }\n', 'src/broken.atto': 'fnc unused( {\n',
});
add('an imported file uses its own folder', 8, main('return four() * 2;', 'import fnc four from "./net/a.atto";\n'), {
  'src/net/a.atto': 'pub fnc four(): int { return twice(2); }\n', 'src/net/b.atto': twice });
add('two such files that use each other', 9, main('return odd(3);', 'import fnc odd from "./net/a.atto";\n'), {
  'src/net/a.atto': 'pub fnc odd(int n): int { if n == 0 { return 0; } return even(n - 1) + 1; }\nfnc base(): int { return 6; }\n',
  'src/net/b.atto': 'fnc even(int n): int { if n == 0 { return base(); } return odd(n - 1) + 1; }\n' });
add('a folder below imports a class of the program\'s folder', 13,
  main('val Config c = new Config(); return serve(c) + size();', 'import fnc serve from "./net/serve.atto";\n'), {
    'src/config.atto': 'pub define class Config as\n  pub let int port = 9;\nend\npub fnc size(): int { return 1; }\n',
    'src/net/serve.atto': 'import class Config from "../config.atto";\nimport fnc size as one from "../config.atto";\npub fnc serve(Config c): int { return c.port + one() + more(); }\n',
    'src/net/more.atto': 'import fnc size from "../config.atto";\nfnc more(): int { return size() + 1; }\n' });

// 2. With an import: unmarked names are for the same namespace only.
for (const [id, from] of [['one name', 'import fnc twice from "./a.atto";\n'], ['another name', 'import fnc twice as twice from "./a.atto";\n']])
  add(`an import of ${id}`, 42, main('return twice(21);', from), { 'src/a.atto': twice });
add('an import under a new name', 42, main('return double(21);', 'import fnc twice as double from "./a.atto";\n'), { 'src/a.atto': twice });
add('an import of the file', 42, main('return a.twice(21);', 'import * as a from "./a.atto";\n'), { 'src/a.atto': twice });
add('an import of an unmarked class', 36, main('val s = new S(); return s.area();', 'import class Square as S from "./a.atto";\n'), { 'src/a.atto': shared });
add('an import of a module that is a function', ['E_UNBOUND', 'src/main.atto', "no module 'Lib'"], main('return 1;', 'import module Lib from "./a.atto";\n'), { 'src/a.atto': 'pub fnc Lib(): int { return 1; }\n' });
add('a circle of imports', ['E_IMPORT_CYCLE'], main('return a();', 'import fnc a from "./a.atto";\n'), {
  'src/a.atto': 'import fnc b from "./b.atto";\npub fnc a(): int { return b(); }\n', 'src/b.atto': 'import fnc one from "./a.atto";\npub fnc b(): int { return 1; }\n' });

// 3. Other namespaces do not share names.
const unknown = ['E_UNBOUND', 'twice'];
add('a child folder', unknown, call, { 'src/child/a.atto': twice });
add('the parent folder', ['src/net/b.atto', 'twice'], main('return b();', 'import fnc b from "./net/b.atto";\n'), {
  'src/net/b.atto': 'pub fnc b(): int { return twice(1); }\n', 'src/a.atto': twice });
for (const [id, path] of [['a child folder', './child/a.atto'], ['the package\'s top folder', '+a.atto']])
  add(`an import of an unmarked name from ${id}`, ['E_PRIVATE', 'src/main.atto'], main('return twice(21);', `import fnc twice from "${path}";\n`), {
    [path.startsWith('+') ? 'a.atto' : 'src/child/a.atto']: twice });
add('an unmarked name of a shared file, used from another folder', ['E_PRIVATE', 'src/net/b.atto'],
  main('return twice(1) + b();', 'import fnc b from "./net/b.atto";\n'), {
    'src/a.atto': twice, 'src/net/b.atto': 'import * as a from "../a.atto";\npub fnc b(): int { return a.twice(1); }\n' });
add('a name of the program\'s folder that no import names', ['src/net/b.atto'],
  main('return twice(1) + b();', 'import fnc b from "./net/b.atto";\n'), {
    'src/a.atto': twice, 'src/net/b.atto': 'pub fnc b(): int { return twice(1); }\n' });
add('the other file is alone', unknown, call, { 'src/a.atto': `use file namespace;\n${twice}` });
add('this file is alone', unknown, `use file namespace;\n${call}`, { 'src/a.atto': twice });
add('a file alone still imports what is public', 42, main('return twice(21);', 'use file namespace;\nimport fnc twice from "./a.atto";\n'), { 'src/a.atto': `use file namespace;\npub ${twice}` });
add('the other file names another namespace', unknown, call, { 'src/a.atto': `use namespace other;\n${twice}` });
add('a package inside the folder', unknown, call, { 'src/inner/.atto.pkg.toml': '[package]\nname = "@a.b.inner"\nversion = "1.0.0"\n', 'src/inner/a.atto': `use namespace src;\n${twice}` });

// 4. One name is one namespace, however a file gets into it.
add('use folder namespace', 42, `use folder namespace;\n${call}`, { 'src/a.atto': twice });
for (const [id, path, header] of [['net/http', 'net/http/b.atto', ''], ['net.http', 'net.http/b.atto', ''], ['a header', 'lib/b.atto', 'use namespace net.http;\n']])
  add(`folder ${id} is net.http`, 42, main('return go();', 'import fnc go from "+net/http/a.atto";\n'), {
    'net/http/a.atto': 'pub fnc go(): int { return twice(21); }\n', [path]: header + twice });
add('a dash in a folder name', 42, `use namespace my_app;\n${call}`, { 'my-app/a.atto': twice });
add('the default namespace', 42, `use default namespace;\n${call}`, { 'src/a.atto': `use default namespace;\n${twice}`, 'src/top.atto': '' });
add('the manifest\'s default file', 42, main('return go();', 'import fnc go from "+a.atto";\n'), {
  'a.atto': 'pub fnc go(): int { return twice(21); }\n', 'src/lib/index.atto': twice }, { manifest: '[namespaces]\ndefault = "src/lib/index.atto"\n' });

// 5. internal.
const hidden = `internal ${twice}`;
add('internal is not shared', unknown, call, { 'src/a.atto': hidden });
add('internal is not importable', ['E_PRIVATE', 'internal', 'src/main.atto'], main('return twice(21);', 'import fnc twice from "./a.atto";\n'), { 'src/a.atto': hidden });
add('internal is not importable through the file', ['internal'], main('return a.twice(21) + b();', 'import * as a from "./a.atto";\n'), { 'src/a.atto': `${hidden}pub fnc two(): int { return 2; }\n`, 'src/b.atto': 'fnc b(): int { return 1; }\n' });
add('internal in its own imported file', 10, main('return ten();', 'import fnc ten from "./net/a.atto";\n'), { 'src/net/a.atto': `${hidden}pub fnc ten(): int { return twice(5); }\n` });
add('two files with one internal name', 15, main('return twice(1) + ten();', 'internal fnc twice(int n): int { return n + 4; }\n'), { 'src/a.atto': `${hidden}fnc ten(): int { return twice(5); }\n` });
add('internal classes', 15, main('val b = new Box(); return b.n + ten();', 'internal define class Box as\n  pub let int n = 5;\nend\n'), {
  'src/a.atto': 'internal define class Box as\n  pub let int n = 10;\nend\nfnc ten(): int { val b = new Box(); return b.n; }\n' });
add('an internal module', 3, main('return m.one() + two();', 'internal define module m as pub fnc one(): int { return 1; } end\n'), { 'src/a.atto': 'internal define module m as pub fnc deux(): int { return 2; } end\nfnc two(): int { return m.deux(); }\n' });
for (const bad of ['internal pub fnc f(): int { return 1; }', 'pub internal fnc f(): int { return 1; }', 'internal define pub class C as\nend',
  'define module m as internal fnc f(): int { return 1; } end', 'internal fnc f(): int { return 1; }\nexport fnc f;'])
  add(`refused: ${bad.split('\n')[0]}`, ['E_'], main('return 1;', `${bad}\n`));

// 6. A namespace holds a name once.
const two = (own, other) => [main('return b();', `${own}\n`), { 'src/b.atto': `${other}\nfnc b(): int { return 1; }\n` }];
const f = 'fnc f(int n): int { return n; }';
const c = 'define class C as\n  pub let int n = 1;\nend';
for (const [own, other] of [[f, 'fnc f(int m): int { return 0; }'], [f, `pub ${f}`], [`internal ${f}`, f], [c, `pub ${c}`], [c, 'fnc C(): int { return 1; }']]) {
  add(`twice: ${own.split('\n')[0]} / ${other.split('\n')[0]}`, ['E_DUPLICATE', 'src/main.atto', 'src/b.atto'], ...two(own, other));
}
// The members of a module are its own names.
const mod = (name, n) => `define module ${name} as\n  pub define class Point as pub int x: ${n}; end\n  pub fnc at(): Point { return new Point(); }\nend\n`;
add('two modules with the same members', 49, main('val p = A.at(); val q = B.at(); return p.x + q.x;'), { 'src/a.atto': mod('A', 42), 'src/b.atto': mod('B', 7) });
add('a module member and a function', 43, main('val p = A.at(); return p.x + at();', 'fnc at(): int { return 1; }\n'), { 'src/a.atto': mod('A', 42) });
add('a name after a module', ['E_DUPLICATE', 'src/main.atto', 'src/b.atto'], ...two(f, mod('B', 7) + f));
add('main twice', ['E_DUPLICATE', 'main'], ...two('', 'pub fnc main(): int { return 2; }'));
add('imported files of one folder', ['E_DUPLICATE', 'src/net/a.atto', 'src/net/b.atto'],
  main('return a.f() + b.f();', 'import * as a from "./net/a.atto";\nimport * as b from "./net/b.atto";\n'), {
    'src/net/a.atto': 'pub fnc f(): int { return 1; }\n', 'src/net/b.atto': 'pub fnc f(): int { return 1; }\n' });
add('the same when one is alone', 3,
  main('return x() + y();', 'import fnc f as x from "./net/a.atto";\nimport fnc f as y from "./net/b.atto";\n'), {
    'src/net/a.atto': 'pub fnc f(): int { return 1; }\n', 'src/net/b.atto': 'use file namespace;\npub fnc f(): int { return 2; }\n' });
add('main belongs to the program', ['main', 'src/a.atto'], main('return helper();'), { 'src/a.atto': 'fnc helper(): int { return main(); }\n' });

// 7. Imports stay with the file that wrote them.
add('two files import different functions of one name', 12, main('return one() * 10 + b();', 'import fnc one from "./x/one.atto";\n'), {
  'src/b.atto': 'import fnc one from "./y/one.atto";\nfnc b(): int { return one(); }\n',
  'src/x/one.atto': 'pub fnc one(): int { return 1; }\n', 'src/y/one.atto': 'pub fnc one(): int { return 2; }\n' });
add('an import of another file is not in scope', ['E_UNBOUND', 'one'], main('return one() + b();'), {
  'src/b.atto': 'import fnc one from "./y/one.atto";\nfnc b(): int { return one(); }\n', 'src/y/one.atto': 'pub fnc one(): int { return 2; }\n' });
add('nor is a module', ['E_VISIBILITY', 'src/main.atto: 1:30: '], main('return m.one() + b();'), {
  'src/b.atto': 'import module m from "./y/m.atto";\nfnc b(): int { return m.one(); }\n', 'src/y/m.atto': 'define pub module m as pub fnc one(): int { return 2; } end\n' });
add('both import one module', 4, main('return m.one() + b();', 'import module m from "./y/m.atto";\n'), {
  'src/b.atto': 'import module m from "./y/m.atto";\nfnc b(): int { return m.one(); }\n', 'src/y/m.atto': 'define pub module m as pub fnc one(): int { return 2; } end\n' });
add('a local that hides an imported name is refused, not guessed', ['E_UNSUPPORTED', 'src/main.atto: 2:31: ', 'port'],
  main('val int port = 3; return a.port() + port;', 'import * as a from "./a.atto";\n'), { 'src/a.atto': 'fnc port(): int { return 80; }\n' });
add('a local of the same name without that import', 83, main('val int port = 3; return b() + port;'), {
  'src/a.atto': 'fnc port(): int { return 80; }\n', 'src/b.atto': 'fnc b(): int { return port(); }\n' });

// 8. Errors name the place that was written.
add('an error in a file that was found', ['src/a.atto: 2:29: ', 'also read for the namespace: src/a.atto'], main('return bad();'), { 'src/a.atto': '\nfnc bad(): int { return 1 + nothing; }\n' });
add('an error after it in the program', ['src/main.atto: 1:54: '], 'pub fnc main(): int { val int n = twice(1);   return nope; }\n', { 'src/a.atto': twice });
add('a wrong argument', ['src/main.atto: 1:36: '], main('return twice(true);'), { 'src/a.atto': twice });
add('an error in an import of a file that was found', ['src/a.atto: 2:1: '], main('return twice(1);'), { 'src/a.atto': `\nimport fnc gone from "./x/a.atto";\n${twice}`, 'src/x/a.atto': 'pub fnc here(): int { return 1; }\n' });

// An actor inside a spawn expression belongs to its function, also when both
// files have one on the same line and column.
const starts = (name, type) => `fnc ${name}(int n): int { val a = spawn actor receives ${type} as receive(ActorMail<${type}> mail): void { return; } end; a.send(${type === 'int' ? 'n' : 'true'}); return n; }\n`;
add('two files that spawn actors without names', 42, main('return p(40) + q(2);'), {
  'src/a.atto': starts('p', 'int'), 'src/b.atto': starts('q', 'bool') }, { actors: 2 });

// 9. The program exports only what its own file publishes.
add('no extra exports', 42, call, { 'src/a.atto': `pub ${twice}pub fnc extra(): int { return 1; }\n` }, { exports: ['main'] });

const build = ({ files, manifest = '' }, index) => new Promise((done) => {
  const root = join(top, String(index));
  for (const [path, text] of Object.entries({ '.atto.pkg.toml': `[package]\nname = "@acme.demo.app"\nversion = "1.0.0"\n${manifest}`, ...files })) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  execFile(attoc, ['--package-root', root, '--entry', 'src/main.atto', '-o', join(root, 'out.wasm')], { encoding: 'utf8' }, (error, stdout, stderr) =>
    done(error ? { error: `${stdout}${stderr}`.trim() || String(error) } : { guest: join(root, 'out.wasm') }));
});
const check = async (one, index) => {
  const { error, guest } = await build(one, index);
  if (Array.isArray(one.want)) {
    if (!error) return 'compiled';
    const missing = one.want.filter((part) => !error.includes(part));
    return missing.length ? `lacks ${JSON.stringify(missing)}: ${error}` : null;
  }
  if (error) return error;
  const module = new WebAssembly.Module(readFileSync(guest));
  const names = WebAssembly.Module.exports(module).filter((e) => e.kind === 'function').map((e) => e.name);
  const instance = new WebAssembly.Instance(module, { atto: new Proxy({}, { get: () => () => {} }) });
  const got = Number(instance.exports.main());
  if (got !== one.want) return `returned ${got}, not ${one.want}`;
  if (one.actors) {
    const count = new Uint8Array(WebAssembly.Module.customSections(module, 'atto.actors')[0])[0];
    if (count !== one.actors) return `has ${count} actors, not ${one.actors}`;
  }
  const extra = one.exports && names.filter((name) => ['twice', 'extra'].includes(name));
  return extra?.length ? `exports ${extra}` : null;
};
let failed = 0;
const queue = cases.map((one, index) => [one, index]).filter(([one]) => !only || one.id.includes(only));
const total = queue.length;
await Promise.all(Array.from({ length: 4 }, async () => {
  for (let next; (next = queue.shift());) {
    const problem = await check(...next);
    if (problem) { failed += 1; console.error(`FAIL ${next[0].id}: ${problem}`); }
  }
}));
rmSync(top, { recursive: true, force: true });
console.log(`namespace access: ${total - failed} of ${total}`);
process.exit(failed ? 1 : 0);
