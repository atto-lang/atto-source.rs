// node package-dependencies.mjs ATTOC: build small packages that use each other.
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const attoc = process.argv[2];
const spec = JSON.parse(readFileSync(new URL('shared-package-dependencies-v1/package-dependencies-v1.json', import.meta.url), 'utf8'));
const top = realpathSync(mkdtempSync(join(tmpdir(), 'atto-packages-')));
const cases = [];
/** `want` is the number that main returns, or the start of the error. */
const add = (id, want, files, more = {}) => cases.push({ id, want, files, ...more });

const table = (name, rows) => Object.keys(rows).length ? `[${name}]\n${Object.entries(rows).map(([k, v]) => `"${k}" = ${v}\n`).join('')}` : '';
const quote = (v) => JSON.stringify(v);
const manifest = ({ name, version = '1.0.0', namespaces = {}, exports = {}, dependencies = {}, sources = {} }) =>
  `[package]\nname = ${quote(name)}\nversion = ${quote(version)}\n`
  + table('namespaces', Object.fromEntries(Object.entries(namespaces).map(([k, v]) => [k, quote(v)])))
  + table('exports', Object.fromEntries(Object.entries(exports).map(([k, v]) => [k, quote(v)])))
  + table('dependencies', Object.fromEntries(Object.entries(dependencies).map(([k, v]) =>
    [k, typeof v === 'string' ? quote(v) : Object.keys(v).length ? `{ ${Object.entries(v).map(([a, b]) => `${a} = ${quote(b)}`).join(', ')} }` : '{}'])))
  + table('sources', Object.fromEntries(Object.entries(sources).map(([k, v]) => [k, quote(v)])));
const sha = (data) => createHash('sha256').update(data).digest();
const u64 = (n) => { const b = Buffer.alloc(8); b.writeBigUInt64LE(BigInt(n)); return b; };
/** tree_sha256 of a folder: every file below it, by path. */
const treeDigest = (files, folder) => {
  const inside = Object.entries(files).filter(([path]) => path.startsWith(`${folder}/`)).map(([path, text]) => [path.slice(folder.length + 1), text]);
  const parts = [Buffer.from('atto-dependency-tree-v1\0'), u64(inside.length)];
  for (const [path, text] of inside.sort((a, b) => (a[0] < b[0] ? -1 : 1))) parts.push(u64(path.length), Buffer.from(path), sha(text));
  return sha(Buffer.concat(parts)).toString('hex');
};
const lockText = ({ root, uses, usesSha256, packages }, files) => '# .atto.lock v1: generated from .zpkg.lock; do not edit by hand\n[lock]\nversion = "1"\n'
  + `root = "${root}"\noffline = "true"\n` + (uses === undefined ? '' : `uses = "${uses}"\n`) + (usesSha256 === undefined ? '' : `uses_sha256 = "${usesSha256}"\n`)
  + [...packages].sort((a, b) => (a.name < b.name ? -1 : 1)).map((p) => `\n[[package]]\nname = "${p.name}"\nversion = "${p.version}"\nsource = "${p.source}"\ntree_sha256 = "${
    p.digestMatches === false ? '0'.repeat(64) : treeDigest(files, p.folder ?? join('app', p.source.replace('vendor:', '')))}"\ndeps = "${p.deps.join()}"\n`).join('');
const header = (namespace) => namespace === 'default' ? '' : `use namespace ${namespace};\n`;

// 1. The spec's graphs. A dependency that no import uses is checked too. This
// compiler reads only .atto.pkg.toml, which has no overrides.
const graphs = spec.graphs.filter((c) => !(c.manifest || c.overrides));
for (const c of graphs) {
  const files = { 'app/src/main.atto': 'pub fnc main(): int { return 1; }\n' };
  for (const [folder, p] of Object.entries(c.packages)) files[`${folder}/.atto.pkg.toml`] = manifest(folder === 'app' ? { ...p, sources: c.sources } : p);
  if (c.zpkgLock !== undefined) files['app/.zpkg.lock'] = c.zpkgLock;
  if (c.lock) files['app/.atto.lock'] = lockText(c.lock, files);
  add(`graph: ${c.id}`, c.error ?? 1, files, { cycles: c.cycles });
}

// Packages that need each other. Their files may not import each other in a circle.
const circle = (back) => ({
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../baz' } } }),
  'app/src/main.atto': "import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.answer(); }\n",
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto', base: 'src/base.atto' }, dependencies: { '@acme.net.http': { path: '../net' } } }),
  'baz/src/lib.atto': "import default as web from pkg '@acme.net.http';\npub fnc answer(): int { return web.more(); }\npub fnc one(): int { return 1; }\n",
  'baz/src/base.atto': 'use namespace base;\npub fnc one(): int { return 1; }\n',
  'net/.atto.pkg.toml': manifest({ name: '@acme.net.http', namespaces: { default: 'src/lib.atto' }, dependencies: { '@acme.bar.baz': { path: '../baz' } } }),
  'net/src/lib.atto': `import ${back} as baz from pkg '@acme.bar.baz';\npub fnc more(): int { return baz.one() + 41; }\n`,
});
const way = [['@acme.bar.baz', '@acme.net.http', '@acme.bar.baz']];
add('packages in a circle', 42, circle('base'), { cycles: way });
add('packages in a circle, and their files too', 'E_IMPORT_CYCLE', circle('default'), { cycles: way });

// The root is in the circle and baz imports it. Both packages have files with
// the same paths, so a path that loses its package gives 900 instead of 1.
const rootCircle = (lib, more = {}) => ({
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', namespaces: { default: 'src/lib.atto', api: 'src/api.atto', 'deep.api': 'src/deep.atto', ones: 'src/ones.atto' }, dependencies: { '@acme.bar.baz': { path: '../baz' } } }),
  'app/src/main.atto': "import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.answer(); }\n",
  'app/src/lib.atto': 'pub fnc one(): int { return 1; }\n',
  'app/src/api.atto': 'use namespace api;\npub fnc one(): int { return 1; }\npub[pkg] fnc ours(): int { return 1; }\nfnc hidden(): int { return 1; }\n',
  'app/src/ones.atto': 'use namespace ones;\ndefine pub module Ones as\n  pub fnc one(): int { return 1; }\nend\n',
  'app/src/deep.atto': 'use namespace deep.api;\npub fnc one(): int { return 1; }\n',
  'app/src/secret.atto': 'use namespace secret;\npub fnc one(): int { return 1; }\n',
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto' }, dependencies: { '@acme.bar.app': { path: '../app' } } }),
  'baz/src/lib.atto': lib,
  'baz/src/api.atto': 'use namespace api;\npub fnc one(): int { return 900; }\npub fnc ours(): int { return 900; }\npub fnc hidden(): int { return 900; }\n',
  'baz/src/ones.atto': 'use namespace ones;\ndefine pub module Ones as\n  pub fnc one(): int { return 900; }\nend\n',
  'baz/src/deep.atto': 'use namespace deep.api;\npub fnc one(): int { return 900; }\n',
  'baz/src/secret.atto': 'use namespace secret;\npub fnc one(): int { return 900; }\n',
  ...more,
});
const rootWay = { cycles: [['@acme.bar.app', '@acme.bar.baz', '@acme.bar.app']] };
// The root's entry uses a file of its namespace without an import, and so does baz.
// The compiler joins such files. In `shared`, baz imports from the entry's namespace.
const joinedRoot = (shared, { lib = 'pub fnc one(): int { return 1; }\n', from = 'default as app', call = 'app.one()', more, files = {}, needs = '', body = '', mark = '', also = '' }) => {
  const own = `use ${shared ? 'default namespace' : 'namespace program'};\n`;
  return rootCircle(`use default namespace;\nimport ${from} from pkg '@acme.bar.app';\n${also}pub fnc answer(): int { return ${call} * 10 + more(); }\n`, {
    'app/src/main.atto': `${own}import default as baz from pkg '@acme.bar.baz';\n${needs}pub fnc main(): int { return baz.answer() + extra() * 0${body}; }\n`,
    'app/src/extra.atto': `${own}${mark}fnc extra(): int { return 1; }\n`,
    'app/src/lib.atto': `use default namespace;\n${lib}`,
    'baz/src/more.atto': `use default namespace;\n${more}`,
    ...files,
  });
};
const limit = 'define pub const int limit = 1;\n';
const ones = (mark, n) => `define ${mark}module Ones as\n  pub fnc one(): int { return ${n}; }\nend\n`;
for (const [id, parts] of Object.entries({
  'a function': { more: 'fnc more(): int { return 9; }\n' },
  'a function, and baz has its own': { more: 'fnc more(): int { return one(); }\nfnc one(): int { return 9; }\n' },
  'a function, and baz has an internal one': { more: 'fnc more(): int { return one(); }\ninternal fnc one(): int { return 9; }\n' },
  'a function by another name': { from: 'fnc one as uno', call: 'uno()', more: 'fnc more(): int { return one(); }\nfnc one(): int { return 9; }\n' },
  'a constant, and baz has its own': { lib: limit, from: 'const limit as most', call: 'most', more: 'define const int limit = 9;\nfnc more(): int { return limit; }\n' },
  'a module, and baz has its own': { lib: ones('pub ', 1), from: 'module Ones as Ob', call: 'Ob.one()', more: 'fnc more(): int { return Ones.one(); }\n', files: { 'baz/src/m.atto': `use default namespace;\n${ones('', 9)}` } },
})) {
  add(`joined: a dependency imports ${id}`, 19, joinedRoot(false, parts), rootWay);
  add(`joined with the entry: a dependency imports ${id}`, 'need an import in this program', joinedRoot(true, parts), { ...rootWay, contains: true });
}
// What the message advises works, and an ordinary mistake keeps its own error and place.
const fine = { more: 'pub fnc more(): int { return 9; }\n', mark: 'pub ', needs: "import fnc extra from './extra.atto';\n", also: "import fnc more from './more.atto';\n" };
add('joined with the entry: imports of the names help', 19, joinedRoot(true, fine), rootWay);
add('joined with the entry: an unknown name keeps its error', "app/src/main.atto: 4:59: E_UNBOUND: unknown name 'oops'", joinedRoot(true, { ...fine, body: ' + oops' }), { ...rootWay, contains: true });
add('joined with the entry: an unknown name in the dependency keeps its error', "@acme.bar.baz/src/more.atto: 2:30: E_UNBOUND: unknown name 'oops'", joinedRoot(true, { ...fine, more: 'pub fnc more(): int { return oops; }\n' }), { ...rootWay, contains: true });
add('joined: a dependency uses a name of the root without an import', 'E_UNBOUND', joinedRoot(false, { more: 'fnc more(): int { return one(); }\n' }), rootWay);
add('joined: a dependency may not reach a private overload of the root', 'E_', joinedRoot(false, { call: 'app.one(5)', more: 'fnc more(): int { return 0; }\n', lib: 'pub fnc one(): int { return 1; }\nfnc one(int n): int { return n + 70; }\n' }), rootWay);
const fromRoot = (what, call) => `import ${what} from pkg '@acme.bar.app';\npub fnc answer(): int { return ${call} + 41; }\n`;
add('a dependency imports a namespace of the root', 42, rootCircle(fromRoot('api', 'api.one()')), rootWay);
add('a dependency imports the default namespace of the root', 42, rootCircle(fromRoot('default as app', 'app.one()')), rootWay);
add('a dependency imports a function of the root', 42, rootCircle(fromRoot('fnc api.one as uno', 'uno()')), rootWay);
add('a dependency imports a module of the root', 42, rootCircle(fromRoot('module ones.Ones as Ones', 'Ones.one()')), rootWay);
add('a dependency imports a dotted namespace of the root', 42, rootCircle(fromRoot('deep.api', 'deep.api.one()')), rootWay);
add('a dependency may not use pub[pkg] of the root', 'E_PRIVATE', rootCircle(fromRoot('api', 'api.ours()')), rootWay);
add('a dependency may not use private names of the root', 'E_PRIVATE', rootCircle(fromRoot('api', 'api.hidden()')), rootWay);
add('a dependency may not import what the root does not list', 'E_PACKAGE_NAMESPACE', rootCircle(fromRoot('secret', 'secret.one()')), rootWay);
// Two files of one namespace: the compiler joins them and writes the imports again.
add('a joined namespace of a dependency imports the root', 42, rootCircle('pub fnc unused(): int { return 0; }\n', {
  'app/src/main.atto': "import tools from pkg '@acme.bar.baz';\npub fnc main(): int { return tools.answer(); }\n",
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { tools: 'src/tools.atto' }, dependencies: { '@acme.bar.app': { path: '../app' } } }),
  'baz/src/tools.atto': "use namespace tools;\nimport api from pkg '@acme.bar.app';\npub fnc answer(): int { return api.one() + more(); }\n",
  'baz/src/more.atto': 'use namespace tools;\nfnc more(): int { return 41; }\n',
}), rootWay);

// 2. The spec's selectors. Each published file returns its own number.
const { namespaces, exports } = spec.importTable;
const sources = { corp: 'https://packages.corp.example/zed' };
const imports = spec.imports;
for (const c of imports) {
  const published = c.namespaces ?? namespaces;
  const number = (file) => 10 + Object.values(published).indexOf(file);
  // The packages that come from `corp` are locked; `baz` is beside the app.
  const corp = Object.entries(spec.importTable.dependencies).filter(([, source]) => source === 'corp').map(([name]) => name);
  const files = {
    'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', sources, dependencies: { '@acme.bar.baz': { path: '../baz' },
      ...Object.fromEntries(corp.map((name) => [name, { version: '1.0.0', source: 'corp' }])) } }),
    'app/src/main.atto': `import ${c.selector} as picked from pkg${c.from ? `:${c.from}` : ''} "${c.source}";\npub fnc main(): int { return picked.which(); }\n`,
    'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: published, exports: c.namespaces ? {} : exports, dependencies: { '@acme.net.http': { path: '../net' } } }),
    'net/.atto.pkg.toml': manifest({ name: '@acme.net.http', namespaces: { http: 'src/http.atto' } }),
    'net/src/http.atto': 'use namespace http;\npub fnc which(): int { return 99; }\n',
  };
  for (const [key, file] of Object.entries(published)) files[`baz/${file}`] = `${header(key)}pub fnc which(): int { return ${number(file)}; }\n`;
  corp.forEach((name, i) => {
    files[`app/vendor/c${i}/.atto.pkg.toml`] = manifest({ name, namespaces: published, exports: c.namespaces ? {} : exports });
    for (const [key, file] of Object.entries(published)) files[`app/vendor/c${i}/${file}`] = `${header(key)}pub fnc which(): int { return ${number(file)}; }\n`;
  });
  files['app/.atto.lock'] = lockText({ root: '@acme.bar.app@1.0.0', packages: corp.map((name, i) => ({ name, version: '1.0.0', source: `vendor:vendor/c${i}`, deps: [] })) }, files);
  add(`import: ${c.id}`, c.error ?? number(c.file), files);
}

// 3. What an import can select, and what stays private.
const library = {
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto', http: 'src/net/http.atto', 'net.tools': 'src/tools.atto', shapes: 'src/shapes.atto', plain: 'src/plain.atto' }, exports: { 'net/http': 'http' } }),
  'baz/src/lib.atto': 'pub fnc version(): int { return 3; }\nfnc secret(): int { return 4; }\n',
  'baz/src/net/http.atto': 'use namespace http;\nimport * as util from "+src/util/math.atto";\nimport * as near from "../util/near.atto";\npub fnc port(): int { return util.twice(40) + near.one(); }\n',
  'baz/src/util/math.atto': 'pub fnc twice(int n): int { return n * 2; }\n',
  'baz/src/util/near.atto': 'pub fnc one(): int { return 1; }\n',
  'baz/src/tools.atto': 'use namespace net.tools;\npub fnc level(): int { return 7; }\n',
  'baz/src/shapes.atto': 'use namespace shapes;\ndefine pub module area as\n  pub fnc square(int n): int { return n * n; }\n  fnc hidden(): int { return 1; }\nend\n',
  'baz/src/plain.atto': 'use namespace plain;\ndefine module box as\n  pub fnc size(): int { return 2; }\nend\n',
};
const app = (source, more = {}) => ({
  ...library,
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../baz' } } }),
  'app/src/main.atto': source, ...more,
});
const use = (id, want, clause, value, more) => add(id, want, app(`${clause} from pkg '@acme.bar.baz';\npub fnc main(): int { return ${value}; }\n`, more));
use('namespace', 81, 'import http', 'http.port()');
use('namespace with its kind', 81, 'import namespace http', 'http.port()');
use('ns', 81, 'import ns http as web', 'web.port()');
use('dotted namespace', 7, 'import net.tools', 'net.tools.level()');
use('dotted namespace with an alias', 7, 'import net.tools as t', 't.level()');
use('default', 3, 'import default as baz', 'baz.version()');
use('default without a name', 'E_SYNTAX', 'import default', 'default.version()');
use('two in one import', 84, 'import http, default as baz', 'http.port() + baz.version()');
use('mixed kinds', 84, 'import (namespace http), (fnc version)', 'http.port() + version()');
use('function of the default namespace', 3, 'import fnc version', 'version()');
use('function of a namespace', 81, 'import fnc http.port', 'port()');
use('function with an alias', 7, 'import fnc net.tools.level as depth', 'depth()');
use('function with a wrong namespace', 'E_PACKAGE_NAMESPACE', 'import fnc ftp.port', 'port()');
use('function that only a namespace has', 'E_UNBOUND', 'import fnc port', 'port()');
use('module', 9, 'import module shapes.area', 'shapes.area.square(3)');
use('module with an alias', 9, 'import module shapes.area as area', 'area.square(3)');
use('private member of a module', 'E_PRIVATE', 'import module shapes.area as area', 'area.hidden()');
use('module without pub', 'E_VISIBILITY', 'import module plain.box as box', 'box.size()');
use('unmarked function', 'E_PRIVATE', 'import fnc secret', 'secret()');
use('unmarked function through the namespace', 'E_PRIVATE', 'import default as baz', 'baz.secret()');
for (const mark of ['internal']) use(`${mark} function`, 'E_', 'import fnc near', 'near()', { 'baz/src/lib.atto': `${mark} fnc near(): int { return 1; }\n` });
// pub[pkg]: every file of its own package, and no other package (atto-spec
// decisions/2026-12-31-module-import-visibility.md).
const marked = `pub[pkg] fnc near(): int { return 5; }
define pub[pkg] class Parcel as pub let int n = 6; end
pub fnc far(): int { return near() + new Parcel().n; }
`;
const lib = { 'baz/src/lib.atto': marked };
// A file holds one module, or functions and classes.
const shut = { 'baz/src/lib.atto': 'define pub[pkg] module shut as pub fnc f(): int { return 7; } end\n' };
const half = { 'baz/src/lib.atto': `define pub module half as
  pub fnc one(): int { return two() - 1; }
  pub[pkg] fnc two(): int { return 2; }
end
` };
use('a function that uses names for its package only', 11, 'import fnc far', 'far()', lib);
for (const [id, clause, value, files = lib] of [
  ['function', 'import fnc near', 'near()'],
  ['function with an alias', 'import fnc near as x', 'x()'],
  ['function through the namespace', 'import default as baz', 'baz.near()'],
  ['class', 'import class Parcel', 'new Parcel().n'],
  ['module', 'import module shut', 'shut.f()', shut],
  ['member of a module', 'import module half', 'half.two()', half],
]) {
  use(`a package's own ${id}`, 'E_PRIVATE', clause, value, files);
}
use('a public member beside one for the package', 1, 'import module half', 'half.one()', half);
// A file with one module, and a file of functions and classes, in a folder of their own.
const inside = (id, want, line, value, source) => add(`inside the package: ${id}`, want, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }),
  'app/src/main.atto': `${line} from "./net/lib.atto";\npub fnc main(): int { return ${value}; }\n`, 'app/src/net/lib.atto': source });
const open = 'pub[pkg] fnc near(): int { return 5; }\ndefine pub[pkg] class Parcel as pub let int n = 6; end\n';
inside('a function', 5, 'import fnc near', 'near()', open);
inside('functions in braces', 5, 'import fnc {near}', 'near()', open);
inside('a function through the file', 5, 'import * as lib', 'lib.near()', open);
inside('an unmarked function', 'E_PRIVATE', 'import fnc near', 'near()', open.replace('pub[pkg] fnc', 'fnc'));
inside('a module', 9, 'import module m', 'm.f() + m.g()',
  'define pub[pkg] module m as\n  pub fnc f(): int { return 4; }\n  pub[pkg] fnc g(): int { return 5; }\nend\n');
inside('a function after a class in a module', 5, 'import module m', 'm.g()',
  'define pub module m as\n  define pub[pkg] class Parcel as pub let int n = 6; end\n  pub[pkg] fnc g(): int { return 5; }\nend\n');
inside('an unmarked member of a module', 'E_', 'import module m', 'm.g()', 'define pub module m as\n  pub fnc f(): int { return 4; }\n  fnc g(): int { return 5; }\nend\n');
add('inside the package: a class', 6, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }),
  'app/src/main.atto': 'import class Parcel from "./net/lib.atto";\npub fnc main(): int { val b = new Parcel(); return b.n; }\n', 'app/src/net/lib.atto': open });
add('inside the package: the program itself', 11, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }),
  'app/src/main.atto': `pub[pkg] fnc own(): int { return near(); }\n${open}pub fnc main(): int { return own() + new Parcel().n; }\n` });
// Every kind that a file can import, a package can import too.
const kinds = { 'baz/src/net/http.atto': `use namespace http;
define pub const int limit = 40;
define pub struct Point as int x; int y; end
define pub enum Light as Red Green end
define pub trait Doubled as
  pub fnc doubled(int n): int { return n * 2; }
end
define pub interface Sized as
  size(): int;
end
define pub actor Worker as
  receive(ActorMail<int> mail): void { return; }
end
pub extension mtd (int self) raised(): int { return self + 1; }
define pub[pkg] enum Inner as One Two end
define pub[pkg] const int secret = 4;
define pub[pkg] actor Quiet as
  receive(ActorMail<int> mail): void { return; }
end
` };
const whole = (id, want, source) => add(`kinds: ${id}`, want, app(source, kinds));
const from = "from pkg '@acme.bar.baz';\n";
whole('constant', 41, `import const http.limit ${from}pub fnc main(): int { return limit + 1; }\n`);
whole('constant with an alias', 40, `import const http.limit as most ${from}pub fnc main(): int { return most; }\n`);
whole('struct', 7, `import type http.Point ${from}pub fnc main(): int { val p = Point{x: 3, y: 4}; return p.x + p.y; }\n`);
whole('struct by its own word', 7, `import struct http.Point ${from}pub fnc main(): int { val p = Point{x: 3, y: 4}; return p.x + p.y; }\n`);
whole('enum', 2, `import enum http.Light ${from}pub fnc main(): int { val Light l = Light.Green; if l == Light.Green then return 2; fi return 1; }\n`);
whole('trait', 10, `import trait http.Doubled ${from}define class A implements Doubled as\n  pub fnc f(): int { return self.doubled(5); }\nend\npub fnc main(): int { return new A().f(); }\n`);
whole('interface', 6, `import interface http.Sized ${from}define class A implements Sized as\n  pub fnc size(): int { return 6; }\nend\npub fnc main(): int { return new A().size(); }\n`);
whole('actor', 1, `import actor http.Worker ${from}pub fnc main(): int { val w = spawn Worker(); w.send(3); return 1; }\n`);
whole('extension method', 9, `import extension http.raised ${from}pub fnc main(): int { return 8.raised(); }\n`);
whole('all through the namespace', 44, `import http ${from}pub fnc main(): int { val w = spawn http.Worker(); w.send(1); val p = new http.Point(1, 3); return http.limit + p.x + p.y; }\n`);
whole("an enum for the package's own files", 'E_PRIVATE', `import enum http.Inner ${from}pub fnc main(): int { return 1; }\n`);
whole("a constant for the package's own files", 'E_PRIVATE', `import const http.secret ${from}pub fnc main(): int { return secret; }\n`);
whole("an actor for the package's own files", 'E_PRIVATE', `import actor http.Quiet ${from}pub fnc main(): int { return 1; }\n`);
whole('the wrong kind', 'E_IMPORT_KIND', `import class http.Light ${from}pub fnc main(): int { return 1; }\n`);

// \`from path\`: the folder of a dependency that lies below this package.
const folder = (id, want, clause, path = 'libs/baz') => add(`from path: ${id}`, want, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path } } }),
  'app/src/main.atto': `import default as baz from ${clause};\npub fnc main(): int { return baz.version(); }\n`,
  [`${path.startsWith('..') ? 'baz' : 'app/libs/baz'}/.atto.pkg.toml`]: manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto' } }),
  [`${path.startsWith('..') ? 'baz' : 'app/libs/baz'}/src/lib.atto`]: 'pub fnc version(): int { return 3; }\n' });
folder('a folder of this package', 3, "path './libs/baz'");
folder('without ./', 3, "path 'libs/baz'");
folder('a folder that the manifest does not list', 'E_PACKAGE_UNDECLARED', "path './libs/other'");
folder('a folder beside the package', 'E_PACKAGE_UNDECLARED', "path '../baz'", '../baz');
folder('pkg:zed is pkg', 3, "pkg:zed '@acme.bar.baz'");
folder('a path dependency is from no other source', 'E_PACKAGE_UNDECLARED', "pkg:npm '@acme.bar.baz'");
add('subpath', 81, app("import fnc port from pkg '@acme.bar.baz/net/http';\npub fnc main(): int { return port(); }\n"));
add('a function import inside an imported file', 6, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }),
  'app/src/main.atto': 'import fnc mid from "./mid.atto";\npub fnc main(): int { return mid(); }\n',
  'app/src/mid.atto': 'import fnc base from "./base.atto";\npub fnc mid(): int { return base() + 1; }\n',
  'app/src/base.atto': 'pub fnc base(): int { return 5; }\n',
});
add('the hidden name of a function import', 'E_RESERVED', app('import fnc version from pkg \'@acme.bar.baz\';\npub fnc main(): int { return AttoFnImport0.version(); }\n'));
add('import over several lines', 81, app("import\n  fnc http.port as p\n  from pkg '@acme.bar.baz';\npub fnc main(): int { return p(); }\n"));

// 4. Each package has its own root and its own names.
const pair = (name, n, more = {}) => ({
  [`${name}/.atto.pkg.toml`]: manifest({ name: `@acme.lib.${name}`, namespaces: { http: 'src/http.atto' }, ...more }),
  [`${name}/src/http.atto`]: `use namespace http;\nimport fnc base from "+src/base.atto";\ndefine pub class Box as\n  int n = 0;\n  constructor(int n) { self.n = n; }\n  pub get(): int { return self.n + ${n}; }\nend\npub fnc port(): int { return base() + ${n}; }\n`,
  [`${name}/src/base.atto`]: `pub fnc base(): int { return ${n * 100}; }\n`,
});
const two = { '@acme.lib.one': { path: '../one' }, '@acme.lib.two': { path: '../two' } };
add('two packages with the same names', 306, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: two }), ...pair('one', 1), ...pair('two', 2),
  'app/src/main.atto': "import http as a from pkg '@acme.lib.one';\nimport http as b from pkg '@acme.lib.two';\nimport fnc base from \"+src/base.atto\";\npub fnc main(): int { return a.port() + b.port() + base(); }\n",
  'app/src/base.atto': 'pub fnc base(): int { return 3; }\n',
});
add('classes with the same name', 13, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: two }), ...pair('one', 1), ...pair('two', 2),
  'app/src/main.atto': "import class http.Box from pkg '@acme.lib.one';\nimport class http.Box as Other from pkg '@acme.lib.two';\npub fnc main(): int {\n  let a = new Box(4);\n  let b = new Other(6);\n  return a.get() + b.get();\n}\n",
});
add('a dependency of a dependency', 103, {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.mid': { path: '../mid' } } }),
  'app/src/main.atto': "import default as mid from pkg '@acme.bar.mid';\npub fnc main(): int { return mid.run(); }\n",
  'mid/.atto.pkg.toml': manifest({ name: '@acme.bar.mid', namespaces: { default: 'src/lib.atto' }, dependencies: { '@acme.lib.one': { path: '../one' } } }),
  'mid/src/lib.atto': "use default namespace;\nimport fnc http.port from pkg '@acme.lib.one';\npub fnc run(): int { return port() + 2; }\n",
  ...pair('one', 1),
});
use('a file path cannot leave its package', 'E_IMPORT_PATH', 'import default as baz', 'baz.version()', {
  'baz/src/lib.atto': 'import fnc main from "../../app/src/main.atto";\npub fnc version(): int { return main(); }\n' });
add('a file path cannot enter another package', 'E_IMPORT_PATH', {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }),
  'app/src/main.atto': 'import fnc one from "+libs/one/src/lib.atto";\npub fnc main(): int { return one(); }\n',
  'app/libs/one/.atto.pkg.toml': manifest({ name: '@acme.bar.one' }), 'app/libs/one/src/lib.atto': 'pub fnc one(): int { return 1; }\n',
});
use('a default entry with another header', 'E_MANIFEST', 'import default as baz', 'baz.version()', { 'baz/src/lib.atto': 'use namespace other;\npub fnc version(): int { return 3; }\n' });
add('the internal folder name', 'E_RESERVED', app('import fnc version from "+__atto_pkg/acme.bar.baz/src/lib.atto";\npub fnc main(): int { return version(); }\n'));
add('a symlinked folder', 'E_PACKAGE_MANIFEST', app('pub fnc main(): int { return 1; }\n', {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../link' } } }) }), { link: ['baz', 'link'] });
add('a version without a lock', 'E_PACKAGE_LOCK', app('pub fnc main(): int { return 1; }\n', {
  'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': '1.0.0' } }) }));
add('the same dependency twice', 'E_PACKAGE_MANIFEST', app('pub fnc main(): int { return 1; }\n', {
  'app/.atto.pkg.toml': `${manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../baz' } } })}"@acme.bar.baz" = { path = "../baz" }\n` }));
add('messages show the package', "'@acme.bar.baz/src/lib.atto'", app("import fnc nothing from pkg '@acme.bar.baz';\npub fnc main(): int { return nothing(); }\n"), { contains: true });

// 5. Locked packages: the files that are compiled are the ones that were locked.
const vendored = (change = (files) => files, extra = {}) => {
  const files = {
    'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': '1.0.0' } }),
    'app/src/main.atto': "import fnc version from pkg '@acme.bar.baz';\npub fnc main(): int { return version(); }\n",
    'app/vendor/baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto' } }),
    'app/vendor/baz/src/lib.atto': 'pub fnc version(): int { return 3; }\n', ...extra,
  };
  files['app/.atto.lock'] = lockText({ root: '@acme.bar.app@1.0.0', packages: [{ name: '@acme.bar.baz', version: '1.0.0', source: 'vendor:vendor/baz', deps: [] }] }, files);
  return change(files);
};
add('a locked package', 3, vendored());
add('a changed file', 'E_PACKAGE_DIGEST', vendored((f) => ({ ...f, 'app/vendor/baz/src/lib.atto': 'pub fnc version(): int { return 4; }\n' })));
add('an added file', 'E_PACKAGE_DIGEST', vendored((f) => ({ ...f, 'app/vendor/baz/.hidden': '' })));
add('a symlink in a locked package', 'E_PACKAGE_DIGEST', vendored(), { link: ['app/src/main.atto', 'app/vendor/baz/src/more.atto'] });
add('a lock that is not in canonical form', 'E_PACKAGE_LOCK', vendored((f) => ({ ...f, 'app/.atto.lock': f['app/.atto.lock'].replace('offline = ', 'offline  = ') })));
add('an old lock header', 'E_PACKAGE_LOCK', vendored((f) => ({ ...f, 'app/.atto.lock': f['app/.atto.lock'].replace('# .atto.lock v1: generated from .zpkg.lock;', '# atto.lock v1: generated;') })));
add('the lock of a dependency is not read', 3, vendored((f) => f, { 'app/vendor/baz/.atto.lock': 'not a lock' }));
add('an npm package', 3, ((files) => ({ ...files, 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { version: '1.0.0', source: 'npm' } } }),
  'app/src/main.atto': "import fnc version from pkg:npm '@acme.bar.baz';\npub fnc main(): int { return version(); }\n" }))(vendored()));
add('a source of a dependency that the root does not define', 'E_PACKAGE_MANIFEST', app('pub fnc main(): int { return 1; }\n', {
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', sources, dependencies: { '@acme.net.http': { version: '1.0.0', source: 'corp' } } }) }));
add('a place in a package with a quoted name', "@acme.'project.1'.foo/src/lib.atto: 1:33", ((files) => {
  const all = { ...files, 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', sources, dependencies: { "@acme.'project.1'.foo": { version: '1.0.0', source: 'corp' } } }),
    'app/src/main.atto': "import fnc version from pkg:corp \"@acme.'project.1'.foo\";\npub fnc main(): int { return version(); }\n",
    'app/vendor/baz/.atto.pkg.toml': manifest({ name: "@acme.'project.1'.foo", namespaces: { default: 'src/lib.atto' } }),
    'app/vendor/baz/src/lib.atto': 'pub fnc version(): int { return oops; }\n' };
  return { ...all, 'app/.atto.lock': lockText({ root: '@acme.bar.app@1.0.0', packages: [{ name: "@acme.'project.1'.foo", version: '1.0.0', source: 'vendor:vendor/baz', deps: [] }] }, all) };
})(vendored()), { starts: true });
use('an npm package is not a Zed package', 'E_PACKAGE_UNDECLARED', 'import default as baz', 'baz.version()', {
  ...vendored(), 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { version: '1.0.0', source: 'npm' } } }),
  'app/src/main.atto': "import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.version(); }\n" });

// 6. The user's dependency folder. `store` stands for ~/.zpkg, where the links lead.
const installed = (source, more = {}) => {
  const files = vendored();
  for (const path of Object.keys(files)) if (path.startsWith('app/vendor/baz/')) { files[path.replace('app/vendor/baz', 'store/baz')] = files[path]; delete files[path]; }
  files['app/.atto.lock'] = lockText({ root: '@acme.bar.app@1.0.0', packages: [{ name: '@acme.bar.baz', version: '1.0.0', source, deps: [], folder: 'store/baz' }] }, files);
  return { ...files, 'home/deps/acme/bar/baz/.keep': '', ...more };
};
const link = ['store/baz', 'home/deps/acme/bar/baz/1.0.0'];
add('an installed package', 3, installed('deps:acme/bar/baz/1.0.0'), { link });
add('not installed', 'E_PACKAGE_MISSING', installed('deps:acme/bar/baz/1.0.0'));
add('only another version is installed', 'E_PACKAGE_MISSING', installed('deps:acme/bar/baz/1.0.0'), { link: ['store/baz', 'home/deps/acme/bar/baz/1.0.1'] });
add('a link to other files', 'E_PACKAGE_DIGEST', installed('deps:acme/bar/baz/1.0.0', { 'store/baz/src/lib.atto': 'pub fnc version(): int { return 9; }\n' }), { link });
add('a lock that names another link', 'E_PACKAGE_LOCK', installed('deps:evil/bar/baz/1.0.0'), { link });
add('a link above the last folder', 'E_PACKAGE_LOCK', { ...installed('deps:acme/bar/baz/1.0.0'), 'real/bar/baz/1.0.0/x': '', 'home/deps/.keep': '', 'home/deps/acme/bar/baz/.keep': undefined }, { link: ['real', 'home/deps/acme'] });
add('a relative ATTO_HOME', 'E_PACKAGE_LOCK', installed('deps:acme/bar/baz/1.0.0'), { link, home: 'home' });
add('an installed package that the manifest does not list', 'E_PACKAGE_UNDECLARED', { ...installed('deps:acme/bar/baz/1.0.0'), 'app/.atto.lock': undefined, 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }) }, { link });

// A second file of a namespace is found through the names that it declares, also
// when it imports from a package itself, and when it lies in the package's own folder.
for (const [id, src] of [['in a folder', 'src/'], ['in the package folder', '']]) {
  const one = (entry, text) => ({ [entry]: text });
  const files = {
    'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../baz' } } }),
    'app/src/main.atto': "import fnc answer from pkg '@acme.bar.baz';\npub fnc main(): int { return answer(); }\n",
    'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: `${src}one.atto` }, dependencies: { '@acme.net.http': { path: '../net' } } }),
    'net/.atto.pkg.toml': manifest({ name: '@acme.net.http', namespaces: { default: `${src}seven.atto` } }),
    ...one(`net/${src}seven.atto`, 'use default namespace;\npub fnc seven(): int { return 7; }\n'),
  };
  const first = 'use default namespace;\npub fnc answer(): int { return ';
  add(`a library ${id}`, 42, { ...files, ...one(`baz/${src}one.atto`, `${first}42; }\n`) });
  add(`a second file ${id}`, 42, { ...files, ...one(`baz/${src}one.atto`, `${first}more(); }\n`), ...one(`baz/${src}two.atto`, 'use default namespace;\nfnc more(): int { return 42; }\n') });
  add(`a second file that imports from a package, ${id}`, 42, { ...files, ...one(`baz/${src}one.atto`, `${first}more(); }\n`),
    ...one(`baz/${src}two.atto`, "use default namespace;\nimport fnc seven from pkg '@acme.net.http';\nfnc more(): int { return seven() + 35; }\n") });
  add(`a second file that imports what it may not, ${id}`, 'E_', { ...files, ...one(`baz/${src}one.atto`, `${first}more(); }\n`),
    ...one(`baz/${src}two.atto`, "use default namespace;\nimport fnc seven from pkg '@acme.net.ghost';\nfnc more(): int { return seven() + 35; }\n") });
}

// A wrong file that nobody uses does not matter, and each of these ends.
const beside = { 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app' }), 'app/src/two.atto': 'fnc more(): int { return 42; }\n' };
const useMore = 'pub fnc main(): int { return more(); }\n';
for (const [id, text] of [
  ['two headers', 'use namespace a;\nuse namespace b;\n'],
  ['a header for the file and one for a namespace', 'use file namespace;\nuse namespace old;\n'],
  ['a header below an import', 'import * as two from "./two.atto";\nuse namespace old;\n'],
  ['an unfinished header', 'use namespace old;\nuse'],
]) add(`an unused file with ${id}`, 42, { ...beside, 'app/src/main.atto': useMore, 'app/src/old.atto': text });
for (const [id, src] of [['in a folder', 'src/'], ['in the package folder', '']]) for (const [first, second] of [['default', 'namespace other'], ['default', 'file namespace'], ['default', 'default namespace'], ['folder', 'default namespace']]) {
  add(`a program with two headers, ${first} and ${second}, ${id}`, src && second === 'file namespace' ? 'E_SYNTAX' : 'E_DUPLICATE', { ...beside, [`app/${src}main.atto`]: `use ${first} namespace;\nuse ${second};\npub fnc main(): int { return 42; }\n` }, { entry: `app/${src}main.atto` });
}
add('a program with a header below an import too', 'E_DUPLICATE', { ...beside, 'app/main.atto': 'use default namespace;\nimport fnc more from "./src/two.atto";\nuse namespace other;\npub fnc main(): int { return more(); }\n' }, { entry: 'app/main.atto' });
// A package never gets what the program declares for itself, also when both use one name.
const mine = (declared, lib, own) => app(`import fnc answer from pkg '@acme.bar.baz';\n${declared}pub fnc main(): int { return answer(); }\n`,
  { 'baz/src/lib.atto': `use default namespace;\n${lib}`, ...(own && { 'baz/src/own.atto': `use default namespace;\n${own}` }) });
const pc = (n, head = 'define class') => `${head} Pc as\n  pub mtd get(): int { return ${n}; }\nend\n`;
const pick = (n) => `fnc pick(): int { return ${n}; }\n`;
const newPc = 'pub fnc answer(): int { val p = new Pc(); return p.get(); }\n';
for (const head of ['define class', 'define pub class', 'pub define class']) {
  add(`own names: ${head} of the program`, 'E_VISIBILITY', mine(pc(70, head), newPc));
  add(`own names: ${head} of both, in a second file`, 9, mine(pc(70, head), newPc, pc(9)));
}
for (const [id, want, declared, lib] of [
  ['a class as a type', 'E_VISIBILITY', pc(70), 'fnc g(Pc p): int { return p.get(); }\npub fnc answer(): int { return 9; }\n'],
  ['a class as a parent', 'E_VISIBILITY', pc(70), 'define class Sub extends Pc as\nend\npub fnc answer(): int { return new Sub().get(); }\n'],
  ['a class of both, in one file', 9, pc(70), newPc + pc(9)],
  ['an enum case like a class', 9, pc(70), 'define enum Way as Pc Qc end\npub fnc answer(): int { val w = Way.Pc; return match w over on Way.Pc -> 9, on Way.Qc -> 0 end; }\n'],
  ['a function as a value', 'E_VISIBILITY', pick(70), 'pub fnc answer(): int { val f = pick; return f(); }\n'],
  ['a function as a value, in parentheses', 'E_VISIBILITY', pick(70), 'pub fnc answer(): int { let f = (pick); return f() + 1; }\n'],
  ['a function as a value, set later', 'E_VISIBILITY', pick(70), 'pub fnc answer(): int { let f = -> 1; set f <- pick; return f(); }\n'],
  ['a function of both as a value', 'E_VISIBILITY', pick(70), 'pub fnc answer(): int { val f = pick; return f(); }\n' + pick(9)],
  ['a variable like a function', 9, pick(70), 'pub fnc answer(): int { let pick = 9; return pick; }\n'],
  ['a parameter like a function', 9, pick(70), 'fnc g(pick: int): int { return pick; }\npub fnc answer(): int { return g(9); }\n'],
  ['an array parameter like a function', 9, pick(70), 'fnc g(Array<int> pick): int { return pick[0]; }\npub fnc answer(): int { return g([9]); }\n'],
  ['a loop variable like a function', 9, pick(70), 'pub fnc answer(): int { let n = 0; for pick in [4, 5] do set n <- n + (pick); done return n; }\n'],
  ['a captured variable like a function', 9, pick(70), 'pub fnc answer(): int { val int pick = 4; val g = -> pick + 5; return g(); }\n'],
  ['a pattern like a function', 9, pick(70), 'define enum L0 { None, Some { pick: int } }\npub fnc answer(): int { val L0 v = L0.Some{pick: 9}; return match v over on L0.None -> 0, on L0.Some { pick } -> pick end; }\n'],
  ['a field like a function', 9, pick(70), 'define class Box as\n  int pick;\n  constructor(int pick) { self.pick = pick; }\n  pub mtd get(): int { return self.pick; }\nend\npub fnc answer(): int { return new Box(9).get(); }\n'],
  ['a function as a value, in a condition', 'E_VISIBILITY', pick(70), 'fnc ap(fnc() => int f): int { return f(); }\npub fnc answer(): int { return ap(true ? pick : -> 1); }\n'],
  ['a function as a value, before a variable', 'E_VISIBILITY', pick(70), 'pub fnc answer(): int { val f = pick; return f(); }\nfnc g(): int { let pick = 1; return pick; }\n'],
  ['a closure parameter like a function', 9, pick(70), 'fnc fold(int s, fnc(int, int) => int f): int { return f(s, 4); }\npub fnc answer(): int { return fold(5, |pick, x| -> x + pick); }\n'],
  ['a middle closure parameter like a function', 9, pick(70), 'pub fnc answer(): int { val fnc(int, int, int) => int g = |a, pick, b| -> a + b; return g(4, 1, 5); }\n'],
  ['a short enum case like a class', 9, pc(70), 'define enum Way as Pc Qc end\npub fnc answer(): int { val w = Way.Pc; return match w over on Pc -> 9, on Qc -> 0 end; }\n'],
  ['a variable like a class', 9, pc(70), 'pub fnc answer(): int { let Pc = 9; return Pc; }\n'],
  ['a typed variable like a class', 9, pc(70), 'pub fnc answer(): int { val Pc: int = 9; return Pc; }\n'],
  ['a loop variable like a class', 9, pc(70), 'pub fnc answer(): int { let n = 0; for Pc in [4, 5] do set n <- n + Pc; done return n; }\n'],
  ['a closure parameter like a class', 9, pc(70), 'pub fnc answer(): int { val fnc(int) => int g = |int Pc| -> Pc + 1; return g(8); }\n'],
  ['a parameter like a class', 9, pc(70), 'fnc g(Pc: int): int { return Pc; }\npub fnc answer(): int { return g(9); }\n'],
  ['an array parameter like a class', 9, pc(70), 'fnc g(Array<int> Pc): int { return Pc[0]; }\npub fnc answer(): int { return g([9]); }\n'],
  ['a function like a class', 9, pc(70), 'fnc Pc(): int { return 9; }\npub fnc answer(): int { return Pc(); }\n'],
  ['a class beside a variable of its name', 'E_VISIBILITY', pc(70), 'fnc g(): int { let Pc = 9; return Pc; }\n' + newPc],
]) add(`own names: ${id}`, want, mine(declared, lib));
for (const [id, want, head, own] of [
  ['a file like a class', 9, 'import * as Pc from "./own.atto";\npub fnc answer(): int { return Pc.f(); }\n', 'pub fnc f(): int { return 9; }\n'],
  ['a module like a class', 9, 'import module Pc from "./own.atto";\npub fnc answer(): int { return Pc.f(); }\n', 'define pub module Pc as\n  pub fnc f(): int { return 9; }\nend\n'],
  ['an imported function like a class', 9, 'import fnc Pc from "./own.atto";\npub fnc answer(): int { return Pc(); }\n', 'pub fnc Pc(): int { return 9; }\n'],
]) {
  const files = mine(pc(70), head);
  files['baz/src/own.atto'] = own;
  add(`own names: ${id}`, want, files);
}
// What a file can call `Pc` itself, in each place where a value of it can stand.
for (const [id, lib] of [
  ['compared', 'pub fnc answer(): int { let Pc = 9; if 1 < Pc and Pc > 1 and Pc eq 9 { return Pc; } return 0; }\n'],
  ['after a colon', 'fnc g(n: int): int { return n; }\npub fnc answer(): int { let Pc = 9; return g(n: Pc) + (false ? 1 : Pc) - 9; }\n'],
  ['before a brace', 'pub fnc answer(): int { let Pc = true; if Pc { return 9; } return 0; }\n'],
  ['in a payload pattern', 'pub fnc answer(): int { val Option<int> v = Some(9); return match v over on Some(Pc) -> Pc, on None -> 0 end; }\n'],
  ['a method', 'define class K as\n  pub mtd Pc(): int { return 9; }\nend\npub fnc answer(): int { return new K().Pc(); }\n'],
  ['a constant below its use', 'pub fnc answer(): int { return Pc; }\ndefine const int Pc = 9;\n'],
  ['a field', 'define struct T as\n  int Pc;\nend\npub fnc answer(): int { val t = T{Pc: 9}; return t.Pc; }\n'],
  ['a closure parameter with a result type', 'pub fnc answer(): int { val fnc(int, int) => int g = |Pc, b| (: int) -> b + Pc; return g(4, 5); }\n'],
  ['a variable with as', 'pub fnc answer(): int { let Pc as int = 9; if Pc eq 9 { return 9; } return 0; }\n'],
  ['a typed loop variable', 'pub fnc answer(): int { let n = 0; for int Pc in [4, 5] do set n <- n + 1; done return n + 7; }\n'],
]) add(`own names: a class of the program, ${id}`, 9, mine(pc(70), lib));
add('own names: a class of the program, the own namespace', 9, { ...mine(pc(70).replace('Pc', 'http'), ''),
  'baz/src/lib.atto': 'pub fnc answer(): int { return 0; }\n',
  'baz/src/net/http.atto': 'use namespace http;\npub fnc f(): int { return 9; }\npub fnc answer(): int { return http.f(); }\n',
  'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto', http: 'src/net/http.atto' } }),
  'app/src/main.atto': `import http as web from pkg '@acme.bar.baz';\n${pc(70).replace('Pc', 'http')}pub fnc main(): int { return web.answer(); }\n` });
for (const [id, want, more] of [['', 'E_VISIBILITY'], [', with a class of its own', 9, pc(9)]]) {
  const http = (text) => `use namespace http;\n${text}`.replaceAll('Pc', 'http');
  add(`own names: new and the name of the own namespace${id}`, want, {
    ...mine('', ''), 'baz/src/lib.atto': 'pub fnc answer(): int { return 0; }\n',
    'baz/src/net/http.atto': http(newPc), ...(more && { 'baz/src/net/own.atto': http(more) }),
    'baz/.atto.pkg.toml': manifest({ name: '@acme.bar.baz', namespaces: { default: 'src/lib.atto', http: 'src/net/http.atto' } }),
    'app/src/main.atto': `import http as web from pkg '@acme.bar.baz';\n${pc(70).replace('Pc', 'http')}pub fnc main(): int { return web.answer(); }\n` });
}
for (const list of ['Aa, Pc', 'Aa, Pc, Bb']) add(`own names: a class of the program in a list of parents, ${list}`, 'E_VISIBILITY', mine(pc(70),
  `define class Aa as\nend\ndefine class Bb as\nend\nfnc z(): int { let Pc = 1; return Pc; }\ndefine class S extends ${list} as\nend\npub fnc answer(): int { return new S().get(); }\n`));
add('own names: a function as a value before a condition', 'E_VISIBILITY', mine(pick(70), 'fnc ap(fnc() => int f, bool b): int { return f(); }\npub fnc answer(): int { val x = true; return ap(pick, x || false); }\n'));
add('own names: a closure parameter like a function, with a result type', 9, mine(pick(70), 'pub fnc answer(): int { val fnc(int, int) => int g = |pick, b| (: int) -> b + pick; return g(4, 5); }\n'));
add('own names: an enum of the program', 'E_VISIBILITY', mine('define enum Pc as Red Green end\n', 'pub fnc answer(): int { val Pc w = Pc.Red; return match w over on Pc.Red -> 70, on Pc.Green -> 0 end; }\n'));
add('own names: a class as the type of a variable', 'E_VISIBILITY', mine(pc(70) + 'pub fnc make(): int { return 1; }\n', 'pub fnc answer(): int { val Pc p = Pc.make(); return 9; }\n'));
add('own names: a trait of both in a list', 9, mine('define pub trait Pc as pc(): int { return 70; } end\n',
  'use default namespace;\ndefine pub trait Dd as dd(): int { return 1; } end\ndefine pub trait Ee as ee(): int { return 1; } end\nfnc z0(): int { let Pc = 1; return Pc; }\ndefine class K implements Dd, Pc, Ee as end\npub fnc answer(): int { return new K().pc(); }\n'.replace('use default namespace;\n', ''),
  'define pub trait Pc as pc(): int { return 9; } end\n'));

// 7. An error names the file, line and column that it is in, as the author wrote them.
const place = (id, where, files) => add(`place: ${id}`, `${where}: E_`, files, { starts: true });
place('in the entry', 'app/src/main.atto: 4:34', app("import default as baz from pkg '@acme.bar.baz';\nimport http\n  from pkg '@acme.bar.baz';\npub fnc main(): int { return 1 + oops; }\n"));
place('after an imported name', 'app/src/main.atto: 2:46', app("import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.version() + oops; }\n"));
place('in a dependency', '@acme.bar.baz/src/lib.atto: 2:33', app("import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.version(); }\n", { 'baz/src/lib.atto': '// one\npub fnc version(): int { return oops; }\n' }));
place('in a file that a dependency imports', '@acme.bar.baz/src/util/math.atto: 3:10', app("import http from pkg '@acme.bar.baz';\npub fnc main(): int { return http.port(); }\n", { 'baz/src/util/math.atto': 'pub fnc twice(int n): int {\n  let m = n;\n  return oops * m;\n}\n' }));
place('in a module', '@acme.bar.baz/src/shapes.atto: 3:43', app("import module shapes.area as area from pkg '@acme.bar.baz';\npub fnc main(): int { return area.square(2); }\n", { 'baz/src/shapes.atto': 'use namespace shapes;\ndefine pub module area as\n  pub fnc square(int n): int { return n * oops; }\nend\n' }));
place('in a second file of the package', 'app/src/more.atto: 2:30', { ...app('import * as more from "./more.atto";\npub fnc main(): int { return more.one(); }\n'), 'app/src/more.atto': '\npub fnc one(): int { return  oops; }\n' });
place('in an import', 'app/src/main.atto: 2:1', app("// one\nimport ftp from pkg '@acme.bar.baz';\npub fnc main(): int { return 1; }\n"));
place('in an import of a dependency', '@acme.bar.baz/src/lib.atto: 1:1', app("import default as baz from pkg '@acme.bar.baz';\npub fnc main(): int { return baz.version(); }\n", { 'baz/src/lib.atto': "import http from pkg '@acme.no.where';\npub fnc version(): int { return 1; }\n" }));
place('a private function', 'app/src/main.atto: 1:1', app("import fnc secret from pkg '@acme.bar.baz';\npub fnc main(): int { return secret(); }\n"));
const broken = '  *gen one(): Generator<int> { yield 1; }\n  pub fnc two(): int { return 2; }\n';
place('in a namespace that cannot be a module', 'app/src/more.atto: 2:3', { ...app('import * as more from "./more.atto";\npub fnc main(): int { return more.two(); }\n'), 'app/src/more.atto': 'use namespace more;\n' + broken });
place('in a module that cannot be read', 'app/src/more.atto: 3:3', { ...app('import module More from "./more.atto";\npub fnc main(): int { return More.two(); }\n'), 'app/src/more.atto': '// one\ndefine pub module More as\n' + broken + 'end\n' });
place('in a manifest', 'app/.atto.pkg.toml: 1:1', app('pub fnc main(): int { return 1; }\n', { 'app/.atto.pkg.toml': manifest({ name: '@acme.bar.app', dependencies: { '@acme.bar.baz': { path: '../gone' } } }) }));

const run = (c, index) => new Promise((done) => {
  const root = join(top, String(index)), wasm = join(root, 'out.wasm');
  for (const [path, text] of Object.entries(c.files)) {
    if (text === undefined) continue;
    mkdirSync(dirname(join(root, path)), { recursive: true }); writeFileSync(join(root, path), text); }
  if (c.link) symlinkSync(join(root, c.link[0]), join(root, c.link[1]));
  execFile(attoc, ['--package', c.entry ?? 'app/src/main.atto', '-o', wasm], { cwd: root, timeout: 60_000, env: { ...process.env, ATTO_HOME: c.home ?? join(root, 'home') } }, (error, out, text) => {
    const warned = text.split('\n').filter((line) => line.includes('W_PACKAGE_CYCLE'));
    const expected = (c.cycles ?? []).map((way) => `warning: W_PACKAGE_CYCLE: ${way.join(' -> ')}; packages that depend on each other cannot be published`);
    if (JSON.stringify(warned) !== JSON.stringify(expected)) return done(`${c.id}: wanted the warnings ${JSON.stringify(expected)}, got ${text.trim()}`);
    if (typeof c.want === 'string') {
      const found = c.starts ? text.startsWith(c.want) : c.contains ? text.includes(c.want) : text.includes(`: ${c.want}`);
      return done(error && found ? null : `${c.id}: wanted ${c.want}, got ${error ? text.trim() : 'a guest'}`);
    }
    if (error) return done(`${c.id}: ${text.trim()}`);
    try {
      const guest = new WebAssembly.Module(readFileSync(wasm));
      const imports = {};
      for (const { module, name } of WebAssembly.Module.imports(guest)) (imports[module] ??= {})[name] = (...given) => { if (name === 'actor_spawn') return 0; if (name !== 'actor_send') throw Error(`host call ${name} ${given}`); };
      const got = Number(new WebAssembly.Instance(guest, imports).exports.main());
      done(got === c.want ? null : `${c.id}: wanted ${c.want}, got ${got}`);
    } catch (e) { done(`${c.id}: ${e}`); }
  });
});
const wrong = [];
if (treeDigest(Object.fromEntries(Object.entries(spec.treeDigest.files).map(([p, t]) => [`x/${p}`, t])), 'x') !== spec.treeDigest.sha256) wrong.push('the digest in this file is not the one of the spec');
const queue = cases.entries();
await Promise.all(Array.from({ length: 4 }, async () => { for (const [i, c] of queue) { const bad = await run(c, i); if (bad) wrong.push(bad); } }));
rmSync(top, { recursive: true });
if (graphs.length !== 82 || imports.length !== 27) wrong.push(`the shared cases changed: ${graphs.length} graphs, ${imports.length} imports`);
console.log(`${cases.length} cases, ${wrong.length} wrong`);
if (wrong.length) { console.error(wrong.join('\n')); process.exit(1); }
