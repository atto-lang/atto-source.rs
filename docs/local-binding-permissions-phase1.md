# Local binding permissions

The default compiler enables `local-owner-permissions` together with all three browser export groups. For direct local class owners, changing a name and changing its referent are separate permissions.

| Binding | Replace the binding | Write to a mutable field or call a writer |
| --- | --- | --- |
| `const` | No | No |
| `let` | Yes | No |
| `val`, `const mut`, `val mut` | No | Yes |
| `let mut` | Yes | Yes |

A redundant `mut` on `val` produces a warning. Writable access still requires ownership, a valid lifetime, an accessible field and the absence of conflicting loans. A move or an assignment that creates a borrow cannot grant write access.

For existing code that writes through a plain `let`, declare the root `let mut` if it is rebound or use `val` for a fixed root. The [build instructions](../README.md#local-owner-permissions) show how to keep the older rule with the browser exports intact. A bare `--no-default-features` also removes those exports.

`tests/local_owner_permissions.rs` checks the default profile. `tests/local_binding_permission_compat.rs` checks the legacy behavior and invariants common to both builds. These tests cover source checking. Index metadata still describes rebinding separately.

Methods declared outside their class carry the receiver as written: `(mut self: X)` and `(mut X self)` may write, `(self: X)` and `(X self)` promise not to, and `(X)` and `(X _)` leave it to the body. `tests/field_receivers.rs` checks this.
