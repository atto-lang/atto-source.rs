# atto-source.rs std.fs API and byte-I/O policy candidate

The compiler owns `stdlib/std/fs_api_policy.atto` and
`stdlib/std/fs_io_policy.atto` as **independent native Atto source**.
No central shared-source compiler import is required. The first file
contains 11 pure rules for valid OpenOptions, owned handle generation,
bounded file reads, copy/dir quotas and recursive-delete admission.
The second contains five pure rules for chunk selection, partial write
progress, read/EOF bounds and append budgets.

Both are ordinary embedded library units, beside `fs_text_policy` and the pure
HTTP status rules in `http_response_policy`:

```atto
import module fs_api_policy from "atto.std/fs_api_policy";
import module fs_io_policy from "atto.std/fs_io_policy";
import module http_response_policy from "atto.std/http_response_policy";
```

`node tests/atto_libraries.mjs` compiles and runs `rs_std_fs_api_policy.atto`
(32 guards), `rs_std_fs_io_policy.atto` (31 guards) and
`rs_std_hosted_policy_vectors.atto` (the 56 shared vectors); each must exit 42.
`tests/hosted_std_policy_imports.rs` checks that the units never reach the
caller's file loader and add no HTTP or filesystem host imports.

These are not `std.fs` host calls, a file or stream API, or a grant of
filesystem authority. The browser filesystem ABI in `src/browser_fs_abi_v1.rs`
is host-only and does not link these functions.

The full API target is [atto-spec #117](https://github.com/atto-lang/atto-spec/pull/117).
The eight-backend SHA-pinned source manifest and all-backend guest gates
are in [atto-platform-conformance #101](https://github.com/atto-lang/atto-platform-conformance/pull/101).
Wasm [#43](https://github.com/atto-lang/atto-source.wasm/pull/43)
and JavaScript [#39](https://github.com/atto-lang/atto-source.js/pull/39)
contain separate, memory-only host VFS implementations; those are not
Atto guest import links.

A production adapter must independently authenticate actor incarnation,
intersect READ/WRITE/directory/remove/recursive permissions, confine
all operations to a tenant-granted root without symlink/TOCTOU escape,
enforce byte/handle quotas, honor cancellation, avoid blocking actor
carriers, and return typed FsError results. Tests must cover exact-head
compiled guest success and denial paths, not simply source equivalence.
