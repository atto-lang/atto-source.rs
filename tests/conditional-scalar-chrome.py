"""Execute the compiler and every scalar guest inside a real headless browser."""
import base64
import json
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
compiler = root / 'target/wasm32-unknown-unknown/release/atto_compiler.wasm'
fixture = root / 'tests/fixtures/pure-conditionals-scalar-v1.json'
html = """<!doctype html><body><script>
try {
  const moduleFrom = bytes => {
    const mod = new WebAssembly.Module(bytes);
    if (WebAssembly.Module.imports(mod).length) throw Error("unexpected imports");
    return new WebAssembly.Instance(mod).exports;
  };
  const api = moduleFrom(Uint8Array.from(atob("COMPILER"), c => c.charCodeAt(0)));
  if (api.abi_version() !== 2) throw Error("bad compiler ABI");
  const data = JSON.parse(atob("FIXTURE"));
  let count = 0;
  for (const c of data.cases) {
    for (const [i,x] of data.inputs.entries()) {
      const src = c.source.replace("pub fnc main(", "fnc probe(") +
        " pub fnc main():int{return probe(" + x + ");}";
      const bytes = new TextEncoder().encode(src);
      if (bytes.length > api.input_capacity()) throw Error("input too large");
      new Uint8Array(api.memory.buffer, api.input_ptr(), bytes.length).set(bytes);
      const label = c.id + "/" + x;
      if (api.compile(bytes.length) !== 0) throw Error("compile failed " + label);
      const ptr = api.result_ptr(), size = api.result_length();
      const guest = moduleFrom(new Uint8Array(api.memory.buffer, ptr, size));
      const expected = c.expected[i];
      if (expected === "checked_overflow") {
        let trapped = false;
        try { guest.main(); } catch (e) {
          trapped = e instanceof WebAssembly.RuntimeError && guest.panic_code.value === 1;
        }
        if (!trapped) throw Error("missing overflow " + label);
      } else if (guest.main() !== BigInt(expected)) throw Error("wrong value " + label);
      count++;
    }
  }
  document.body.textContent = "passed=" + count;
} catch(e) { document.body.textContent = "failed=" + e; }
</script></body>"""
data = json.loads(fixture.read_text())
if len({c['id'] for c in data['cases']}) != 12 or data['inputs'] != list(range(-12, 21)):
    raise ValueError("incomplete corpus")
with tempfile.TemporaryDirectory() as tmp:
    page = Path(tmp) / 'test.html'
    page.write_text(html.replace("COMPILER", base64.b64encode(compiler.read_bytes()).decode())
                    .replace("FIXTURE", base64.b64encode(fixture.read_bytes()).decode()))
    result = subprocess.run(['google-chrome', '--headless', '--disable-gpu',
                             '--user-data-dir=' + tmp + '/profile', '--dump-dom', page.as_uri()],
                            check=True, timeout=120, text=True, stdout=subprocess.PIPE)
    if '<body>passed=396</body>' not in result.stdout:
        raise RuntimeError(result.stdout[:200])
    print('Chrome wasm32 compiler and 396 Wasm guest outcomes passed')
