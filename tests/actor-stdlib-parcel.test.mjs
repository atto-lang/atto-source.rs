// Execute the actual emitted guest. Check the wire value before delivery,
// including a value that cannot round-trip through a JavaScript Number.
import test from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const source = readFileSync(new URL('./fixtures/actor-mail/parcel.atto', import.meta.url), 'utf8');
function compile(input, diagnostic) {
  const dir = mkdtempSync(join(tmpdir(), 'actor-mail-'));
  try {
    const src = join(dir, 'mail.atto'), dest = join(dir, 'mail.wasm');
    writeFileSync(src, input);
    const run = spawnSync(process.env.ATTOC || 'target/release/attoc', [src, '-o', dest],
      {encoding: 'utf8', timeout: 30000});
    assert.ifError(run.error);
    assert.equal(run.signal, null);
    if (diagnostic) {
      assert.notEqual(run.status, 0);
      assert.match(run.stderr, new RegExp('\\b' + diagnostic + '\\b'));
      assert.ok(!existsSync(dest));
      return;
    }
    assert.equal(run.status, 0, run.stderr);
    return new WebAssembly.Module(readFileSync(dest));
  } finally {
    rmSync(dir, {recursive:true, force:true});
  }
}

for (const [op, number] of [['move!',42n], ['take!',-9007199254740993n]]) {
  test(op + ' delivers the declared integer to a separate actor memory', () => {
    const input = source.replace('move!',op).replace('42',String(number));
    const module = compile(op === 'move!' ? input : input.replace('int value','int amount').replace('mail.value.value','mail.value.amount'));
    const sent = [], output = [];
    let actor;
    function instantiate() {
      return new WebAssembly.Instance(module, {atto:{
        actor_spawn(type) {
          assert.equal(type,0);
          assert.equal(actor,undefined);
          actor = instantiate();
          actor.exports.actor_init(type);
          return 0;
        },
        actor_send(ref,word) { sent.push([ref,word]); },
        print_i64(value) { output.push(value); },
        print_newline() {},
      }});
    }
    const main = instantiate();
    assert.equal(main.exports.main(),0n);
    assert.deepEqual(sent,[[0,number]]);
    assert.ok(actor.exports.memory instanceof WebAssembly.Memory);
    assert.ok(main.exports.memory instanceof WebAssembly.Memory);
    assert.notEqual(main.exports.memory,actor.exports.memory);
    new Uint8Array(main.exports.memory.buffer).fill(0);
    actor.exports.actor_receive(0,sent[0][1],0n);
    assert.deepEqual(output,[number]);
    assert.equal(actor.exports.panic_code.value,0);
  });
}

for (const [label, input, code] of [
  ['implicit send',source.replace('move! parcel','parcel'),'E_OWNERSHIP'],
  ['second transfer',source.replace('return 0;', 'sink.send(move! parcel); return 0;'),'E_MOVED'],
  ['private field',source.replace('pub let int', 'private let int'),'E_UNSUPPORTED_TYPE'],
  ['reuse',source.replace('return 0;', 'return parcel.value;'),'E_MOVED'],
  ['loan',source.replace('let parcel','val parcel').replace('sink.send','val reader = borrow! mut parcel; sink.send').replace('return 0;', 'return reader.value;'),'E_BORROW'],
  ['wrong class','define class Other as pub let int value = 3; end\n'+source.replace('new Parcel()', 'new Other()'),'E_TYPE'],
  ['integer injection',source.replace('move! parcel','42'),'E_TYPE'],
  ['unknown projection',source.replace('mail.value.value','mail.value.other'),'E_TYPE'],
  ['raw word escape',source.replace('mail.value.value','mail.value'),'E_TYPE'],
  ['additional field',source.replace('42;', '42; pub let int other = 9;'),'E_UNSUPPORTED_TYPE'],
  ['string pointer',source.replace('int value = 42','string value = "hello"'),'E_UNSUPPORTED_TYPE'],
]) test('reject '+label,()=>compile(input,code));
