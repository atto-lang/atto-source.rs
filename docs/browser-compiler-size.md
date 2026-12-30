# Measuring the browser compiler

Use the same Rust checkout for both builds. Keep the stripped release and the
copy with symbols in separate target directories. The release check still
uses the raw byte count of the full compiler, with a limit of 1,048,576 bytes.

```bash
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
cargo +1.85.1 build --locked --offline --release --bin attoc
cargo +1.85.1 rustc --locked --offline --release --lib --target wasm32-unknown-unknown -- -C link-arg=--max-memory=67108864
CARGO_TARGET_DIR=target/named CARGO_PROFILE_RELEASE_STRIP=none \
  cargo +1.85.1 rustc --locked --offline --release --lib --target wasm32-unknown-unknown -- -C link-arg=--max-memory=67108864
artifact=wasm32-unknown-unknown/release/atto_compiler.wasm
node scripts/profile-browser-compiler.mjs "target/$artifact"
node scripts/profile-browser-compiler.mjs "target/named/$artifact"
```

Profile the two builds separately. The named build labels its own functions.
An optional second path supplies names for a stripped copy of that same file. The profiler rejects
mismatched non-custom sections before joining by function index. It assumes an
import-free compiler. Use `c++filt -s rust` to read legacy mangled Rust names.
The names are diagnostic metadata and stay out of the download.

The diagnostic build on e98d8cb7 had 7,971 functions. Its largest bodies were
`check::FnCx::stmt_checked` (63,906 bytes), `compile_prelexed_mode_with_direct`
(54,670 bytes) and `parser::Parser::parse_stmt` (39,184 bytes). Even after
removing metadata, that build differed from the standard release by 83 bytes
and had different section contents. Do not reuse its indexes for the release.

## Comparing a candidate

With Binaryen 123, Node 22 or newer and Chromium installed, run
`bash ci/compare-browser-compiler.sh` after building the release artifacts above.
Set `WASM_OPT` and `CHROME_BIN` to the executable paths when required.
The script writes a new directory under `target/browser-comparison.*`.
It checks the candidate's exports, runs the guest and project tests, compares
against the native compiler and exercises the candidate in Chromium. Only use
reports from a successful run. The experiment does not publish artifacts.

Measurements for e98d8cb7 on Linux with Rust 1.85.1, in bytes.

| Compiler | Raw | gzip 9 | Brotli 11 |
| --- | ---: | ---: | ---: |
| Full release | 3,282,412 | 955,764 | 761,779 |
| Full API with selected Binaryen passes | 2,947,435 | 937,984 | 752,286 |
| Single-file experiment without optional entry points | 3,014,022 | 885,614 | 707,963 |

The last row is a separate development experiment that removed project,
index, JS, strict and typed-recovery entry points and their dispatch branches.
It only ran a single guest returning 42. It cannot replace the full API.
All three exceed the raw release limit. Compression measures transfer cost
and cannot establish compliance with that limit.

## Loading the compiler once per page

The browser fixture in `tests/browser/index.html` creates one loader for the
compiler URL. Serve the Wasm response with `Content-Type: application/wasm`.
For a precompressed gzip response, also set `Content-Encoding: gzip` and
vary on `Accept-Encoding` when supporting uncompressed clients.

`compilerLoader(url)` returns a function. Repeated and concurrent calls share
one promise for a compiled `WebAssembly.Module`. HTTP, decoding, ABI and
timeout failures clear it for a later retry. Use a new loader when changing
the compiler version. Send the module to each worker via structured clone.
Each worker instantiates its own compiler with private linear memory and
compiles the submitted Atto source locally. It then instantiates the guest
Wasm separately with checked host imports.

Run `node --test tests/browser-compiler-loader.test.mjs` and
`node tests/browser-e2e.mjs` with the release artifact. The Chromium test
checks one streamed compiler request and compares encoded and decoded
body sizes to the files served. This measures the local fixture only.
