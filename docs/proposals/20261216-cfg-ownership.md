# CFG ownership

Tracks #2281. Proposed implementation contract, NOT_EXECUTED.

Worklist fixed point over reachable edges; lattice tracks possible ownership states and outstanding loans. Require definite ownership for consumption; joins union possible states, reject ambiguous use; loop backedges converge; exits discharge linear obligations. Test diamonds, loops, unreachable blocks, partial moves, exceptional/cancel exits.

Coordinate https://github.com/atto-lang/atto-spec/pull/883, https://github.com/atto-lang/atto-spec/pull/885 and https://github.com/atto-lang/atto-spec/pull/886 plus earlier #866–869 in atto-spec. Audit existing implementation before changing it. Require executable positive/negative tests and exact-head receipts. No implementation claim.
