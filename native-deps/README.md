# Scoped archive sessions

Trusted Linux x86-64 preview for straight-line archive_store calls. Keep
this feature out of tenant builds. Only the host can choose the checker,
grant, worker paths and approved digest. Use a private build directory.

Build the checker from the matching atto-source.llvm checkout.

```sh
(cd "$LLVM" && c++ -std=c++17 -Isrc/main/cpp native-deps/session-check.cpp -o session-check)
export ATTO_SESSION_CHECKER="$LLVM/session-check"
(cd native && cargo build --locked --features native-session-v1 --bin oresc)
ln -s native/target/debug/oresc driver
./driver --native-session-v1 regular archive_store session_blocking "$HASH" "$SOURCE" > guest.o &&
  cc guest.o "$LLVM/native-deps/launch.c" -o guest
```

Use absolute paths for LLVM and the .atto source. Run the linked program
in a private directory with arguments
`regular archive_store session_blocking HASH MANAGER MANIFEST HELPER STORE LENGTH`.
Supply exactly LENGTH bytes on stdin followed by EOF (0 through 1048576).
An interrupted write may have committed. Do not automatically replay it.
See atto-platform-conformance/native-session-v1 for live SQLite tests.

## Locked byte-returning native imports

Use a trusted regular Linux host and the matching atto-source.llvm
checkout. LLVM, SOURCE and all runtime paths must be absolute. HASH is
the operator-approved lowercase SHA-256. The compiler checks one import
and one return of a Bytes call. Never provide this driver to a tenant VM.

```sh
set -eu
export ATTO_BUFFER_CHECKER="$PWD/buffer-check"
c++ -std=c++17 -I"$LLVM/src/main/cpp" "$LLVM/native-deps/buffer-check.cpp" -o "$ATTO_BUFFER_CHECKER"
(cd native && cargo build --locked --features native-buffer-v1 --bin oresc)
native/target/debug/oresc --native-dep-v1 regular reverse reverse_blocking "$HASH" "$SOURCE" 'bytes->bytes' > guest.o
cc guest.o "$LLVM/native-deps/launch.c" -o guest
./guest regular reverse reverse_blocking "$HASH" "$MANAGER" "$MANIFEST" \
  "$HELPER" "$STORE" "$LOCK" "$LENGTH" < input.bin > frame.bin
```

The trusted host supplies the ABI 1.2 lock, a private working directory,
a deadline and exactly LENGTH bytes through EOF. Require exit zero, then
one little-endian unsigned 32-bit length of at most 1048576 followed by
exactly that many bytes. The shared launcher rechecks the grant and
replaces the guest process with the manager. See
atto-platform-conformance/native-buffer-v1 for both C and C++ fixtures.
