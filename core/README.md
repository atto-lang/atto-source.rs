# core

`error.atto`, `option.atto`, `result.atto` and `types.atto` belong to this compiler.

Shared modules are in `stdlib/core`. They are pinned copies from
[atto-common-source](https://github.com/atto-lang/atto-common-source); change them there.
`vendor/atto-stdlib/lock.json` names the version. Programs import them by name:

```atto
import module slice from "atto.core/slice";
```

`tests/atto_libraries` runs the shared test programs of `slice`, `perf_policy`, `sync`
and `tcp_policy`. The shared `iter` takes functions as parameters, which this import
path cannot compile yet, so it is not copied here.

The small `slice`, `iter` and `cmp` files in `tests/fixtures/core-namespace` are only
input for the tests of `import namespace ... from "+core/..."`.
