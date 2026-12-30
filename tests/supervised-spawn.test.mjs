import assert from 'node:assert/strict';
import test from 'node:test';
import {supervisedHost} from '../runtime/supervised-spawn.mjs';

// Isolate host scheduling from compiler availability. A tiny Wasm guest
// re-exports the send and receive hooks and allocates two private pages.
// All section sizes in this fixture fit in one unsigned LEB128 byte.
const str = s => [s.length, ...Buffer.from(s)];
const section = (id, ...body) => [id, body.length, ...body];
const i32 = 0x7f, i64 = 0x7e;
const mod = new WebAssembly.Module(Uint8Array.from([
    0, 97, 115, 109, 1, 0, 0, 0,
    ...section(0, ...str('atto.string_mail.v1'), 1),
    ...section(1, 3, 0x60, 2, i32, i64, 0, 0x60, 3, i32, i64, i64, 0, 0x60, 1, i32, 0),
    ...section(2, 2, ...str('atto'), ...str('actor_send_string'), 0, 0,
        ...str('atto'), ...str('observe'), 0, 1),
    ...section(3, 1, 2),
    ...section(5, 1, 0, 2),
    ...section(7, 4, ...str('send'), 0, 0, ...str('actor_receive'), 0, 1,
        ...str('actor_init'), 0, 2, ...str('memory'), 2, 0),
    ...section(10, 1, 2, 0, 0x0b)
]));

function setup(observe, automatic = true) {
    const owner = {capacity: 2, generation: 1, active: true, authorize: () => true};
    const failures = [];
    const host = supervisedHost(mod, {observe}, [['workers', owner]],
        automatic ? {onFailure: failure => failures.push(failure)} : {});
    const spawn = () => host.imports['atto.supervisor.workers'].spawn_actor(0);
    const sender = host.instantiate();
    function send(id, value) {
        new Uint8Array(sender.memory.buffer)[0] = value;
        sender.send(id, 1n);
    }
    return {host, failures, owner, send, spawn};
}

test('round robin, snapshot, independent sequence, no inline delivery', async () => {
    const seen = [];
    const {host, spawn, send} = setup((_, packed, sequence) => {
        const offset = Number(packed >> 32n);
        const read = id => new Uint8Array(host.lookup(id).guest.memory.buffer)[offset];
        seen.push([read(a), read(b), sequence]);
    });
    const a = spawn(), b = spawn();
    send(a, 65);
    send(a, 66);
    send(b, 67);
    assert.equal(host.deliverNextString(a), false);
    assert.deepEqual(seen, []);
    await host.whenIdle();
    assert.deepEqual(seen, [[65, 0, 1n], [0, 67, 1n], [66, 0, 2n]]);
    send(b, 68);
    await host.whenIdle();
    assert.deepEqual(seen.at(-1), [0, 68, 2n]);
});

test('handler trap retires one child, releases capacity and preserves peer turns', async () => {
    let count = 0;
    const {host, failures, spawn, send} = setup(() => {
        if (++count === 1) {
            memory.grow(1);
            throw new Error('failed turn');
        }
    });
    const a = spawn(), b = spawn();
    const memory = host.lookup(a).guest.memory;
    send(a, 65);
    send(a, 66);
    send(b, 67);
    await host.whenIdle();
    assert.equal(count, 2);
    assert.equal(failures.length, 1);
    assert.equal(failures[0].id, a);
    assert.match(failures[0].error.message, /failed turn/);
    assert.equal(new Uint8Array(memory.buffer)[65536], 0);
    assert.throws(() => send(a, 65), /invalid/);
    assert.ok(spawn() > b);
});

test('retirement and generation changes fence queued work', async () => {
    let count = 0;
    const {host, owner, spawn, send} = setup(() => count++);
    const a = spawn(), b = spawn();
    send(a, 65);
    send(b, 66);
    assert.ok(host.retire(a));
    owner.generation++;
    await host.whenIdle();
    assert.equal(count, 0);
    assert.equal(host.size, 0);
});

test('self-send yields after a bounded batch and saturation preserves admitted mail', async () => {
    let count = 0;
    const {host, spawn, send} = setup(() => {
        if (++count === 1) send(a, 66);
    });
    const a = spawn();
    for (let n = 0; n < 64; n++) send(a, 65);
    assert.throws(() => send(a, 65), /full/);
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(count, 32);
    await host.whenIdle();
    assert.equal(count, 65);
});

test('manual delivery stays available without a failure sink', async () => {
    let count = 0;
    const {host, spawn, send} = setup(() => count++, false);
    const a = spawn();
    send(a, 65);
    await host.whenIdle();
    assert.equal(count, 0);
    assert.ok(host.deliverNextString(a));
    assert.equal(count, 1);
});

test('automatic scalar delivery requires consistent protocol metadata', () => {
    const protocol = (...flags) => section(0, ...str('atto.mail_protocols.v1'), ...flags);
    const guest = (...sections) => new WebAssembly.Module(Uint8Array.from([
        0, 97, 115, 109, 1, 0, 0, 0,
        ...sections.flat(),
        ...section(1, 1, 0x60, 2, i32, i64, 0),
        ...section(2, 1, ...str('atto'), ...str('actor_send'), 0, 0)
    ]));
    const automatic = module => supervisedHost(module, {}, [], {onFailure() {}});
    for (const bad of [
        guest(), guest(protocol()), guest(protocol(4)), guest(protocol(3)),
        guest(protocol(1), protocol(1)),
        guest(protocol(2), section(0, ...str('atto.string_mail.v1'), 1))
    ]) assert.throws(() => automatic(bad), /mailbox metadata/);
    assert.doesNotThrow(() => automatic(guest(protocol(1, 2))).instantiate());
    assert.doesNotThrow(() => supervisedHost(guest(), {actor_send() {}}, []).instantiate());
});

test('revoking a binding retires idle and queued children and fences saved references', async () => {
    let calls = 0;
    const {host, owner, spawn, send} = setup(() => calls++);
    const ref = host.imports['atto.supervisor.workers'].reference();
    const a = spawn(), b = spawn();
    send(a, 65);
    assert.equal(host.revoke({...owner}), false);
    assert.equal(host.revoke(owner), true);
    assert.equal(host.revoke(owner), false);
    assert.equal(host.size, 0);
    assert.equal(host.lookup(b), undefined);
    assert.throws(() => send(a, 66), /invalid/);
    assert.equal(spawn(), 0);
    assert.equal(host.imports.atto.spawn_under(ref, 0), 0);
    await host.whenIdle();
    assert.equal(calls, 0);
});

test('revocation inside final authorization aborts publication', () => {
    const {host, owner, spawn} = setup(() => {});
    let checks = 0;
    owner.authorize = () => {
        if (++checks === 2) host.revoke(owner);
        return true;
    };
    assert.equal(spawn(), 0);
    assert.equal(checks, 2);
    assert.equal(host.size, 0);
    assert.equal(spawn(), 0);
});
