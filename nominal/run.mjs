// Host for the rs backends: runs a Wasm module's `main` and prints the value it
// returns. It offers parking, printing and the two clocks; any other import traps.
import fs from 'node:fs';
const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
let memory;
const park = new Int32Array(new SharedArrayBuffer(4));
const offered = {
  park_ns: ns => { Atomics.wait(park, 0, 0, Math.min(1000, Number(ns) / 1e6)); },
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
