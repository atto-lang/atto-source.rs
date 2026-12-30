// One immutable module per loader. Every worker creates its own instance.
export function compilerLoader(url, {timeoutMs = 15000} = {}) {
  let pending;
  async function load() {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      const response = await fetch(url, {signal: controller.signal});
      if (!response.ok) throw new Error('compiler HTTP ' + response.status);
      const module = await WebAssembly.compileStreaming(response);
      if (WebAssembly.Module.imports(module).length) throw new Error('unexpected compiler imports');
      const probe = new WebAssembly.Instance(module).exports;
      const required = ['abi_version', 'compile', 'input_ptr', 'input_capacity',
        'result_ptr', 'result_length', 'error_ptr'];
      if (!required.every(name => typeof probe[name] === 'function') ||
          probe.abi_version() !== 2 || !(probe.memory instanceof WebAssembly.Memory)) {
        throw new Error('invalid compiler ABI');
      }
      return module;
    } finally {
      clearTimeout(timer);
    }
  }
  return () => pending ??= load().catch(error => {
    pending = undefined;
    throw error;
  });
}
