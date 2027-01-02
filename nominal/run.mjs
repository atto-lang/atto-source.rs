// Host for the rs backends: runs a Wasm module's `main` and prints the value it
// returns. JSPI preserves guest stacks while a timer or child is pending.
import fs from 'node:fs';
const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
let memory;
const offered = {
  print_str: (at, length) => fs.writeSync(1, new Uint8Array(memory.buffer, at >>> 0, length >>> 0)),
  print_newline: () => fs.writeSync(1, '\n'),
  monotonic_ns: () => process.hrtime.bigint(),
  unix_ms: () => BigInt(Date.now()),
};
const tasks = new Map();
let next = 1n;
const asyncGuest = WebAssembly.Module.imports(module).some(({module, name}) =>
  module === 'atto' && ['task_spawn', 'task_await', 'sleep_ms'].includes(name));
if (asyncGuest) {
  if (!WebAssembly.Suspending || !WebAssembly.promising) {
    throw new Error('This guest requires WebAssembly JSPI');
  }
  offered.sleep_ms = new WebAssembly.Suspending(async ms => {
    if (ms < 0n || ms > 2147483647n) throw new RangeError('invalid timer duration');
    await new Promise(resolve => setTimeout(resolve, Number(ms)));
    return 0n;
  });
  offered.task_spawn = (index, ...values) => {
    const run = WebAssembly.promising(exports['task_' + index]);
    const id = next++;
    // Copy arguments now, then enter the compiled child on the next turn.
    const task = Promise.resolve().then(() => run(...values));
    task.catch(() => {}); // Observe rejection until the owner awaits it.
    tasks.set(id, task);
    return id;
  };
  offered.task_await = new WebAssembly.Suspending(async id => {
    if (!tasks.has(id)) throw new Error('unknown or consumed task');
    const result = tasks.get(id);
    tasks.delete(id);
    return result;
  });
}
const imports = {};
for (const { module: from, name, kind } of WebAssembly.Module.imports(module)) {
  if (kind !== 'function') throw new Error(`unsupported ${kind} import ${from}.${name}`);
  const host = from === 'atto' && Object.hasOwn(offered, name) ? offered[name] : undefined;
  (imports[from] ??= {})[name] = host ?? (() => { throw new Error(`guest called host import ${from}.${name}`); });
}
const { exports } = await WebAssembly.instantiate(module, imports);
memory = exports.memory;
const result = asyncGuest ? await WebAssembly.promising(exports.main)() : exports.main();
while (tasks.size) {
  const pending = Array.from(tasks.entries());
  await Promise.all(pending.map(([, task]) => task));
  for (const [id] of pending) tasks.delete(id);
}
console.log(String(result));
