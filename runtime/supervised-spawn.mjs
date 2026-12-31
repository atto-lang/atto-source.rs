// Single-thread, synchronous admission for the browser Wasm guest. Only the
// trusted host supplies bindings. Their names are selectors, never credentials.
export function supervisedHost(mod, atto, bindings, {onFailure} = {}) {
    const children = new Map();
    const imports = Object.create(null);
    const authorities = new WeakMap();
    imports.atto = Object.create(atto, {
        spawn_under: {value: (ref, type) => authorities.get(ref)?.(type) ?? 0}
    });
    const sections = WebAssembly.Module.customSections(mod, 'atto.string_mail.v1');
    if (sections.length > 1) throw new TypeError('duplicate string mailbox metadata');
    const strings = new Uint8Array(sections[0] ?? 0);
    const metadata = WebAssembly.Module.customSections(mod, 'atto.mail_protocols.v1');
    const protocols = new Uint8Array(metadata[0] ?? 0);
    if (metadata.length > 1 || (metadata.length && (!protocols.length ||
        (strings.length && strings.length !== protocols.length) ||
        protocols.some((kind, i) => kind > 3 || (kind === 3) !== (strings[i] === 1)))) ||
        strings.some(flag => flag > 1)) {
        throw new TypeError('invalid mailbox metadata');
    }
    const page = 65536;
    const utf8 = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true});
    const live = c => c && c.owner.active === true && c.owner.generation === c.generation;

    // Supplying a failure sink opts into automatic delivery. Keep one
    // ready entry per child and yield to the event loop after a bounded batch.
    const automatic = onFailure !== undefined;
    if (automatic && typeof onFailure !== 'function')
        throw new TypeError('expected a failure callback');
    // Manual hosts still supply their own actor_send import. In automatic
    // mode a single queue per actor covers scalar and string protocols.
    if (automatic) {
        if (!protocols.length && WebAssembly.Module.imports(mod).some(
            item => item.module === 'atto' && item.name === 'actor_send'))
            throw new TypeError('automatic scalar delivery requires mailbox metadata');
        Object.defineProperty(imports.atto, 'actor_send', {value(id, value) {
            const c = children.get(id);
            if (!live(c) || (c.protocol !== 1 && c.protocol !== 2))
                throw new RangeError('invalid scalar mailbox');
            if (typeof value !== 'bigint' || BigInt.asIntN(64, value) !== value ||
                (c.protocol === 2 && value !== 0n && value !== 1n))
                throw new RangeError('invalid scalar value');
            if (c.inbox.length >= 64) throw new RangeError('scalar mailbox full');
            c.inbox.push(value);
            wake(id);
        }});
    }
    const ready = new Set();
    let scheduled = false;
    let idle;
    let resolveIdle;

    function wake(id) {
        if (!automatic) return;
        ready.add(id);
        if (!scheduled) {
            scheduled = true;
            idle = new Promise(resolve => { resolveIdle = resolve; });
            setTimeout(pump, 0);
        }
    }

    function pump() {
        try {
            for (let turns = 0; turns < 32 && ready.size; turns++) {
                const id = ready.values().next().value;
                ready.delete(id);
                const c = children.get(id);
                if (!c) continue;
                if (!live(c)) {
                    retire(id);
                    continue;
                }
                try {
                    deliver(id);
                } catch (error) {
                    // Never retry a turn whose effects may already be visible.
                    retire(id);
                    onFailure({id, type: c.type, generation: c.generation, error});
                    continue;
                }
                if (children.has(id) && c.inbox.length) ready.add(id);
            }
        } finally {
            if (ready.size) setTimeout(pump, 0);
            else {
                scheduled = false;
                resolveIdle();
            }
        }
    }

    // Bind these imports separately for every instance. Source offsets have
    // meaning only in the sending instance and never enter the queue.
    function instantiate() {
        if (!strings.length) return new WebAssembly.Instance(mod, imports).exports;
        let guest;
        const local = Object.create(imports.atto);
        Object.defineProperty(local, 'actor_send_string', {value(id, packed) {
            const c = children.get(id);
            if (!live(c) || c.protocol !== 3) throw new RangeError('invalid string mailbox');
            const offset = Number(BigInt.asUintN(64, packed) >> 32n);
            const length = Number(packed & 0xffffffffn);
            if (c.inbox.length >= 64 || length > page - c.bytes)
                throw new RangeError('string mailbox full');
            const bytes = new Uint8Array(guest.memory.buffer, offset, length).slice();
            utf8.decode(bytes);
            c.inbox.push(bytes);
            c.bytes += length;
            wake(id);
        }});
        if (typeof atto.print_utf8 === 'function') {
            Object.defineProperty(local, 'print_str', {value(offset, length) {
                atto.print_utf8(utf8.decode(new Uint8Array(guest.memory.buffer, offset, length)));
            }});
        }
        guest = new WebAssembly.Instance(mod, {...imports, atto: local}).exports;
        return guest;
    }

    let next = 1;
    let initializing = false;
    const owners = new Map();
    for (const [slot, owner] of bindings) {
        const key = 'atto.supervisor.' + slot;
        if (owners.has(owner) || !/^[A-Za-z][A-Za-z0-9_]{0,31}$/.test(slot) || key in imports ||
            !Number.isSafeInteger(owner.capacity) || owner.capacity < 1 ||
            typeof owner.authorize !== 'function') {
            throw new TypeError('invalid or duplicate supervisor binding');
        }
        const capacity = owner.capacity;
        const generation = owner.generation;
        if (!Number.isSafeInteger(generation) || generation < 1) {
            throw new TypeError('invalid supervisor generation');
        }
        const owned = new Set();
        owners.set(owner, owned);
        // Authorization can re-enter the host. Check binding identity again
        // before publishing a child, even if the owner still appears active.
        const admitted = type => owners.has(owner) && owner.authorize(type, generation) === true &&
            owner.generation === generation && owner.active === true && owners.has(owner);
        const ref = Object.freeze(Object.create(null));
        imports[key] = Object.freeze({
            reference: () => ref,
            spawn_actor(type) {
                if (initializing || !Number.isInteger(type) || type < 0 || next > 0x7fffffff ||
                    owned.size >= capacity) return 0;
                initializing = true;
                try {
                    if (!admitted(type)) return 0;
                    const count = protocols.length || strings.length;
                    if (count && type >= count) return 0;
                    const protocol = protocols[type] ?? (strings[type] === 1 ? 3 : 0);
                    const guest = instantiate();
                    guest.actor_init(type);
                    // Initialization can re-enter host code and revoke authority.
                    if (!admitted(type) || owned.size >= capacity) return 0;
                    const id = next++;
                    owned.add(id);
                    children.set(id, {type, guest, owner, generation, owned, protocol,
                        inbox: protocol === 3 || (automatic && protocol) ? [] : null, bytes: 0, sequence: 0n, busy: false});
                    return id;
                } finally {
                    initializing = false;
                }
            }
        });
        authorities.set(ref, imports[key].spawn_actor);
    }
    function deliver(id) {
        const c = children.get(id);
        if (!live(c) || !c.inbox?.length || c.busy) return false;
        if (c.sequence === 0x7fffffffffffffffn) throw new RangeError('mail sequence exhausted');
        if (c.protocol !== 3) {
            c.busy = true;
            try {
                c.guest.actor_receive(c.type, c.inbox.shift(), ++c.sequence);
                return true;
            } finally {
                c.busy = false;
            }
        }
        const memory = c.guest.memory.buffer;
        const offset = memory.byteLength - page;
        const data = c.inbox.shift();
        c.bytes -= data.length;
        const target = new Uint8Array(memory, offset, data.length);
        c.busy = true;
        try {
            target.set(data);
            c.guest.actor_receive(c.type, (BigInt(offset) << 32n) | BigInt(data.length), ++c.sequence);
            return true;
        } finally {
            // A guest memory.grow can detach the original view.
            new Uint8Array(c.guest.memory.buffer, offset, data.length).fill(0);
            c.busy = false;
        }
    }

    function retire(id) {
        const c = children.get(id);
        if (!c) return false;
        ready.delete(id);
        if (c.inbox) {
            if (c.protocol === 3) for (const bytes of c.inbox) bytes.fill(0);
            c.inbox.length = 0;
            c.bytes = 0;
        }
        c.owned.delete(id);
        return children.delete(id);
    }

    return Object.freeze({
        imports: Object.freeze(imports),
        instantiate,
        retire,
        revoke(owner) {
            const owned = owners.get(owner);
            if (!owned) return false;
            owners.delete(owner);
            for (const id of owned) retire(id);
            return true;
        },
        whenIdle() { return idle ?? Promise.resolve(); },
        deliverNextString(id) {
            return !automatic && deliver(id);
        },
        lookup(id) {
            const c = children.get(id);
            if (!live(c)) return;
            return {type: c.type, guest: c.guest, owner: c.owner};
        },
        get size() { return children.size; }
    });
}
