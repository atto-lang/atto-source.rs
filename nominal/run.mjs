// Host for the rs backends: runs a Wasm module's `main` and prints the value it
// returns. It offers printing and the two clocks; any other import traps.
import fs from 'node:fs';
const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
let memory;
const offered = {
  print_str: (at, length) => fs.writeSync(1, new Uint8Array(memory.buffer, at >>> 0, length >>> 0)),
  print_newline: () => fs.writeSync(1, '\n'),
  monotonic_ns: () => process.hrtime.bigint(),
  unix_ms: () => BigInt(Date.now()),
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
