#!/usr/bin/env bash
# Isolate the resolver from code generation. Use the compiler's actual
# reserved words and span predicate without pulling in the full AST checker.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
{
    echo 'pub const SOURCE_CAP: usize = 65536; pub use diag::{Diagnostic,Pos};'
    echo "pub mod import_link {"
    sed -n "/^pub(crate) const TEST_SCALAR_ALIASES:/,/^];/p" src/import_link.rs
    echo "}"
    echo 'pub mod parser {'
    sed -n '/^const RESERVED:/,/^];/p; /^pub fn is_reserved(/,/^}/p' src/parser.rs
    echo '}'
    sed -n '/^pub(crate) fn is_scoped_span_guest(/,/^}/p' src/lib.rs
    # Include the actual diagnostic types and formatting. Report generation
    # invokes the full compiler, which is outside this resolver-only harness.
    echo 'pub mod diag {'
    awk '{ print } /^impl std::fmt::Display for Diagnostic / { display=1 } display && /^}/ { exit }' src/diag.rs
    echo '}'
    for module in lexer library import_v2 import_tree static_import_graph incremental_declaration_id named_impl module_lower; do
        printf '#[path="%s/src/%s.rs"] pub mod %s;\n' "$PWD" "$module" "$module"
    done
} > "$tmp/focus.rs"
rustc --edition=2021 --crate-name atto_compiler --crate-type rlib "$tmp/focus.rs" -o "$tmp/libatto_compiler.rlib"
for suite in static_import_graph import_tree shared_nominal_matrix; do
    rustc --edition=2021 --test "tests/$suite.rs" --extern atto_compiler="$tmp/libatto_compiler.rlib" -o "$tmp/$suite"
    "$tmp/$suite" --quiet
done
