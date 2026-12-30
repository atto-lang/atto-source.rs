# H1 lowering obligations

Run `rustc --edition=2021 --test transition_ir.rs -o /tmp/ir && /tmp/ir` here. This standalone verifier models a straight-line commit path. Production lowering remains gated.

Map actor-local event class IDs and stable state tags to typed HIR. Split each guard and target into AOT branches. Track loans and staged writes per logical field, preserving disjointness through AoS, inverted and blocked layouts. Reject repeated reads of the same field in this conservative subset. Lower packed operations at word granularity, prove offsets and tail masks, and preserve sparse graph versions. Full lowering additionally needs definite cleanup on every abort, dominance of bounds and epoch checks at all joins, a single atomic compare-and-commit operation and a transactional outbox for durable effects. The Fence and Commit pair must stay adjacent and lower together. A record passing this checker alone grants no executable authority.

One commit permits zero or one Publish marker in this model. Duplicate publication,
actor or epoch substitution and version wrap are rejected. Run the parser, table
and commit checks with `cargo test --test actor_flat_machine_parser --test scalar_machine_commit_reference`.
Cargo discovers these targets automatically.
