// Single-thread, synchronous admission for the browser Wasm guest. Only the
// trusted host supplies bindings. Their names are selectors, never credentials.
export function supervisedHost(mod, atto, bindings) {
    const children = new Map();
    const imports = Object.create(null);
    const authorities = new WeakMap();
    imports.atto = Object.create(atto, {
        spawn_under: {value: (ref, type) => authorities.get(ref)?.(type) ?? 0}
    });
    let next = 1;
    let initializing = false;
    const owners = new Set();
    for (const [slot, owner] of bindings) {
        const key = 'atto.supervisor.' + slot;
        if (owners.has(owner) || !/^[A-Za-z][A-Za-z0-9_]{0,31}$/.test(slot) || key in imports ||
            !Number.isSafeInteger(owner.capacity) || owner.capacity < 1 ||
            typeof owner.authorize !== 'function') {
            throw new TypeError('invalid or duplicate supervisor binding');
        }
        owners.add(owner);
        const capacity = owner.capacity;
        const generation = owner.generation;
        if (!Number.isSafeInteger(generation) || generation < 1) {
            throw new TypeError('invalid supervisor generation');
        }
        const admitted = type => owner.authorize(type, generation) === true &&
            owner.generation === generation && owner.active === true;
        const owned = new Set();
        const ref = Object.freeze(Object.create(null));
        imports[key] = Object.freeze({
            reference: () => ref,
            spawn_actor(type) {
                if (initializing || type < 0 || next > 0x7fffffff ||
                    owned.size >= capacity) return 0;
                initializing = true;
                try {
                    if (!admitted(type)) return 0;
                    const guest = new WebAssembly.Instance(mod, imports).exports;
                    guest.actor_init(type);
                    // Initialization can re-enter host code and revoke authority.
                    if (!admitted(type) || owned.size >= capacity) return 0;
                    const id = next++;
                    owned.add(id);
                    children.set(id, {type, guest, owner, generation, owned});
                    return id;
                } finally {
                    initializing = false;
                }
            }
        });
        authorities.set(ref, imports[key].spawn_actor);
    }
    return Object.freeze({
        imports: Object.freeze(imports),
        lookup(id) {
            const c = children.get(id);
            if (!c || c.owner.active !== true || c.owner.generation !== c.generation) return;
            return {type: c.type, guest: c.guest, owner: c.owner};
        },
        retire(id) {
            const c = children.get(id);
            if (!c) return false;
            c.owned.delete(id);
            return children.delete(id);
        },
        get size() { return children.size; }
    });
}
