# Compile-time actor upgrade check v1

`attoc` can refuse to build a new version of an actor when a hot upgrade could not derive its state from the old one (atto-cbc21 HU02 and HU03).

```sh
attoc --actor-state-manifest=v1.manifest v1.atto -o v1.wasm
attoc --upgrade-from=v1.manifest --actor-state-manifest=v2.manifest v2.atto -o v2.wasm
```

Both options also work with `--check`. A refused upgrade exits 1 and writes neither the module nor a manifest. The options do not change the module.

| Change in the new version | Result |
| --- | --- |
| Field with the same name and type | carried, whatever its initializer, order or `let`/`val` |
| New field with an int or bool literal initializer | starts from the literal |
| New field with any other initializer, such as `1 + 1` | `E_UPGRADE_FIELD_UNSOURCED` |
| Field removed, renamed or retyped | `E_UPGRADE_MIGRATE_MISSING` |
| Mail type or actor kind changed | `E_UPGRADE_SEAM_INCOMPATIBLE` |
| Actor removed | `E_UPGRADE_ACTOR_REMOVED` |
| Manifest edited, truncated or unknown | `E_UPGRADE_MANIFEST_INVALID` |
| Compile mode that does not record actor state | `E_UPGRADE_UNSUPPORTED`, or a usage error |

The rules and codes match atto-source.llvm #2508 and atto-source.java #3953. The manifest format does not, because an in-place upgrade never crosses backends.

## Limits

- **There is no live actor upgrade in this compiler yet.** The check says whether the state could be derived. No runtime here carries it over.
- The check is opt-in, and it trusts that the manifest describes the code that is running. A runtime that adds live upgrades must check again.
- There is no syntax for writing a migration yet (atto-spec `proposals/actor-upgrade-from-syntax-v1.md`), so a refused change has to become a derivable one.
