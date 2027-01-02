// Host for the rs backends: runs a Wasm module's `main` and prints the value it returns.
//
//   node nominal/run.mjs program.wasm [--allow-read=data,settings.txt] [--allow-write[=out]] [--allow-env[=HOME,APP_*]]
//
// and the same with deny instead of allow. It offers printing, the two clocks, sleeping, and the files and variables that the
// options name, see files.mjs and env.mjs. Any other import traps.
import fs from 'node:fs';
import { environment, isAboutEnvironment } from './env.mjs';
import { files, grants } from './files.mjs';
const [program, ...options] = process.argv.slice(2);
const module = await WebAssembly.compile(fs.readFileSync(program));
const granted = files('.', grants(options.filter((option) => !isAboutEnvironment(option))));
const variables = environment(options.filter(isAboutEnvironment));
let memory;
/** What the program will take next. */
let kept;
const bytes = (at, length) => new Uint8Array(memory.buffer, at >>> 0, length >>> 0);
// A program's own String can hold what is not valid UTF-8. No path or variable has such a name.
const nameAt = (at, length) => {
  try { return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes(at, length)); } catch { return '\0'; }
};
/** How many bytes it can take, or minus that for the name of what went wrong. */
function answer(operation) {
  try {
    kept = operation() ?? new Uint8Array();
    return kept.length;
  } catch (error) {
    kept = Buffer.from(error.message);
    return -kept.length;
  }
}
const offered = {
  print_str: (at, length) => fs.writeSync(1, bytes(at, length)),
  print_newline: () => fs.writeSync(1, '\n'),
  monotonic_ns: () => process.hrtime.bigint(),
  unix_ms: () => BigInt(Date.now()),
  // Nothing else of this program can run meanwhile, so the thread may wait.
  sleep_ms: (duration) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Number(duration)); },
  read_text: (at, length) => answer(() => granted.read(nameAt(at, length))),
  write_text: (at, length, text, size) => answer(() => granted.write(nameAt(at, length), bytes(text, size))),
  env_state: (at, length) => variables.state(nameAt(at, length)),
  env_text: (at, length) => answer(() => Buffer.from(variables.text(nameAt(at, length)))),
  take_text: (at) => { bytes(at, kept.length).set(kept); },
};
const imports = {};
for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
  if (kind !== 'function') throw new Error(`unsupported ${kind} import ${from}.${name}`);
  const host = from === 'atto' && Object.hasOwn(offered, name) ? offered[name] : undefined;
  (imports[from] ??= {})[name] = host ?? (() => { throw new Error(`guest called host import ${from}.${name}`); });
}
const { exports } = await WebAssembly.instantiate(module, imports);
memory = exports.memory;
console.log(String(exports.main()));
