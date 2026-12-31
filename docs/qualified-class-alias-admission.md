# Four constructor spellings: bounded compatibility slice

Candidate, not executed. Prefix new is the baseline. .new, .make and direct calls share the existing nominal class checker only for explicit scalar/enum constructors. Direct calls keep existing callable families and reject local shadowing. Authored make methods keep the existing method resolution and visibility; direct and .new aliases are withheld when a make/new member would conflict. Constructor-free classes retain E_NEW_REQUIRED for direct calls; protected state and synthetic internal classes are excluded.

Fresh root authority is awarded only when syntax identifies the same nominal owner and typed lowering resolves to its private generated constructor index. This is not evidence of four-mode mutability, exclusive receiver support, allocation-free native execution, or backend parity. Exact-head Rust and Wasm guest execution required. Legacy direct-call rejection fixture remains unchanged.
