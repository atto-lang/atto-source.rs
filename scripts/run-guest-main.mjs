// Compile one .atto file, run its `main` and exit with the value it returns.
//   node scripts/run-guest-main.mjs <attoc> <file>
// Exit 1: the compiler rejected the file. Exit 125: the program did not run.
import {spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const [compiler, source] = process.argv.slice(2);
const dir = mkdtempSync(join(tmpdir(), 'atto-guest-'));
try {
  const output = join(dir, 'guest.wasm');
  const built = spawnSync(compiler, [source, '-o', output], {encoding: 'utf8'});
  if (built.status === 0) {
    const {exports} = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(output)), {});
    process.exitCode = Number(exports.main());
  } else {
    process.stderr.write(built.error ? `${built.error}\n` : built.stdout + built.stderr);
    process.exitCode = built.error || built.signal ? 125 : 1;
  }
} catch (error) {
  console.error(error);
  process.exitCode = 125;
} finally {
  rmSync(dir, {recursive: true, force: true});
}
