#!/usr/bin/env python3
"""Extract the pinned source-only nominal frontend from an authorized checkout."""
import argparse
import hashlib
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("source_repo", type=Path)
    parser.add_argument("commit")
    parser.add_argument("destination", type=Path)
    parser.add_argument("--alloc-string-source", help="exact common-source revision of the vendored allocation String module")
    parser.add_argument("--json-text-source", help="exact common-source revision of the vendored JSON text object module")
    args = parser.parse_args()
    root = args.destination.resolve()
    # The extracted crate lives at frontend/nominal_shared in the LLVM checkout.
    # Its compiler-owned source is the same canonical locked library used by
    # the rest of the repository; keep one compile-time source location.
    compiler_root = root.parent.parent
    src = root / "src"
    (src / "frontend").mkdir(parents=True, exist_ok=True)
    tracked_sources = []

    def git(*command):
        return subprocess.check_output(["git", "-C", str(args.source_repo), *command]).decode("utf-8")

    commit = git("rev-parse", args.commit).strip()
    tree = git("rev-parse", commit + "^{tree}").strip()

    upstream_linker = git("show", commit + ":src/module_link.rs")
    library_paths = ["stdlib/core/budget_growth_v2.atto", "stdlib/core/html_text_width_v1.atto",
                     "stdlib/core/utf8_width_v1.atto"]
    for module, path in (("alloc/string", "stdlib/alloc/string.atto"),
                         ("std/json_text_object", "stdlib/std/json_text_object.atto")):
        if module in upstream_linker:
            library_paths.append(path)
    for path in library_paths:
        expected = subprocess.check_output(["git", "-C", str(args.source_repo),
                                            "show", commit + ":" + path])
        canonical = compiler_root / path
        if not canonical.is_file() or canonical.read_bytes() != expected:
            raise SystemExit(f"canonical locked source differs from pinned frontend: {canonical}; "
                             "synchronize the root shared-library lock before extraction")

    def read(path):
        tracked_sources.append(path)
        return git("show", commit + ":" + path)

    def write(path, text):
        out = root / path
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text)

    def excerpt(text, start, stop):
        first = text.index(start)
        return text[first:text.index(stop, first)].rstrip() + "\n"

    def swap(text, old, new):
        """Replace text that the pinned source has exactly once."""
        if text.count(old) != 1:
            raise SystemExit(f"upstream source changed, expected exactly once: {old!r}")
        return text.replace(old, new)

    nominal = read("src/frontend/nominal.rs")
    # Coverage sites are part of the shared parser, and only Cranelift counts them.
    write("src/frontend/nominal.rs", nominal.replace("pub(crate)", "pub")
          .replace("mod coverage;\npub use", "#[allow(dead_code)]\nmod coverage;\n#[allow(unused_imports)]\npub use")
          .replace("mod purity;", "#[allow(dead_code)]\nmod purity;")
          .replace("mod messages;", "#[allow(dead_code)]\nmod messages;")
          # Only the index of Cranelift asks where names are.
          .replace("pub use names::", "#[allow(unused_imports)]\npub use names::"))
    if "mod borrow_audit;" in nominal:
        audit = read("src/frontend/nominal_borrow_audit.rs")
        write("src/frontend/nominal_borrow_audit.rs", audit)
        if "nominal_borrow_cells.rs" in audit:
            write("src/frontend/nominal_borrow_cells.rs", read("src/frontend/nominal_borrow_cells.rs"))
    http = read("src/frontend/nominal_http.rs")
    write("src/frontend/nominal_http.rs", http.replace("pub(crate)", "pub"))
    if "mod nio;" in nominal:
        nio = read("src/frontend/nominal_nio.rs")
        write("src/frontend/nominal_nio.rs", nio.replace("pub(crate)", "pub"))
    if "mod cli;" in nominal:
        cli = read("src/frontend/nominal_cli.rs")
        write("src/frontend/nominal_cli.rs", cli.replace("pub(crate)", "pub"))
    if "mod generic_actor;" in nominal:
        actor = read("src/frontend/nominal_actor.rs")
        write("src/frontend/nominal_actor.rs", actor.replace("pub(crate)", "pub"))
    if "mod generics;" in nominal:
        generics = read("src/frontend/nominal_generics.rs")
        write("src/frontend/nominal_generics.rs", generics.replace("pub(crate)", "pub"))
    if "mod mail;" in nominal:
        mail = read("src/frontend/nominal_mail.rs")
        write("src/frontend/nominal_mail.rs", mail.replace("pub(crate)", "pub"))
    if "mod migration;" in nominal:
        migration = read("src/frontend/nominal_migration.rs")
        write("src/frontend/nominal_migration.rs", migration.replace("pub(crate)", "pub"))
        write("src/frontend/nominal_migration_test.rs", read("src/frontend/nominal_migration_test.rs"))
    if "mod enums;" in nominal:
        enums = read("src/frontend/nominal_enum.rs")
        write("src/frontend/nominal_enum.rs", enums.replace("pub(crate)", "pub"))
    if "mod errors;" in nominal:
        errors = read("src/frontend/nominal_error.rs")
        write("src/frontend/nominal_error.rs", errors.replace("pub(crate)", "pub"))
    if "mod targets;" in nominal:
        targets = read("src/frontend/nominal_targets.rs")
        write("src/frontend/nominal_targets.rs", targets.replace("pub(crate)", "pub"))
    if "mod stream;" in nominal:
        stream = read("src/frontend/nominal_stream.rs")
        write("src/frontend/nominal_stream.rs", stream.replace("pub(crate)", "pub"))
    if "mod coverage;" in nominal:
        coverage = read("src/frontend/nominal_coverage.rs")
        write("src/frontend/nominal_coverage.rs", coverage.replace("pub(crate)", "pub"))
    for module in ("inverted", "columns", "function", "held", "alias", "arrow", "double", "thread", "inference", "namespace", "export", "interface", "liveness", "constant", "pair", "protocol", "messages", "extension", "names"):
        if f"mod {module};" in nominal:
            # `const` is a word of Rust, so that module has a longer name.
            file = "const" if module == "constant" else module
            path = f"src/frontend/nominal_{file}.rs"
            write(path, read(path).replace("pub(crate)", "pub"))
    if "mod messages;" in nominal:
        write("src/frontend/nominal_messages_test.rs", read("src/frontend/nominal_messages_test.rs").replace(
            "../../tests/fixtures/", "../../../../nominal-compiler/tests/fixtures/"))
    if "mod purity;" in nominal:
        purity = read("src/frontend/nominal_purity.rs")
        write("src/frontend/nominal_purity.rs", purity.replace("pub(crate)", "pub")
              .replace("crate::nominal_frontend::check", "crate::check"))

    lexer = read("src/frontend.rs")
    helpers = [line + "\n" for line in lexer.splitlines()
               if line.startswith("pub(crate) const DEFAULT_NAMESPACE:")]
    if len(helpers) != 1:
        raise SystemExit("upstream frontend constants changed")
    helpers += [
        excerpt(lexer, "pub(crate) fn line_break_width(", "\nfn whitespace_width("),
        excerpt(lexer, "pub(crate) fn integer_digits(", "\n#[derive"),
        excerpt(lexer, "pub(crate) fn skip_block_comment(", "\ntype LexicalFailure"),
        excerpt(lexer, "pub(crate) fn reject_source_unicode_controls(", "\n/// Token-aware resource-class"),
    ]
    write("src/frontend/mod.rs",
          "//! Pinned source lexer helpers needed by the nominal frontend and module linker.\n"
          "pub(crate) mod quoted_source;\npub(crate) mod nominal;\n"
          "#[allow(dead_code)]\n#[path = \"../../../src/primitive_spelling.rs\"]\n"
          "pub(crate) mod primitive_spelling;\n\n" + "\n".join(helpers))
    write("src/frontend/quoted_source.rs", read("src/quoted_source.rs"))

    scalar = read("src/functional_pipelines_core.rs")
    # Scalar-only helpers follow this function, so stop at its closing brace.
    sum_name = excerpt(scalar, "pub(crate) fn reserved_sum_name(", "\n}\n") + "}\n"
    linked = excerpt(scalar, "#[derive(Clone, Copy, PartialEq, Eq)]\npub(crate) enum LinkedImportKind",
                     "\n/// Preserve the separately parsed function graph").replace("pub(crate)", "pub")
    write("src/functional_pipelines.rs",
          "//! Linked source graph identities from the original shared frontend.\n\n"
          + sum_name + "\n" + linked)

    linkage = read("src/module_link.rs")
    linkage = linkage.replace("use crate::functional_pipelines::{Fn as ScalarFn, LinkedImportKind, LinkedUnit};",
                              "use crate::functional_pipelines::{LinkedImportKind, LinkedUnit};")
    scalar_start=linkage.index("/// Link explicitly named public scalar helpers")
    nominal_start=linkage.index("pub(crate) fn load_nominal_linked_units", scalar_start)
    linkage=linkage[:scalar_start]+ "/// Resolve the named nominal source graph.\n" + linkage[nominal_start:]
    linkage=linkage.replace("typed Option/Result/trap is unsupported by the Cranelift scalar backend",
                             "typed sum constructors are reserved import identifiers")
    controls = "            crate::frontend::reject_source_unicode_controls(&source)?;"
    if "pub(crate) fn load_for_index(" in linkage:
        # Only Cranelift's index asks which files were read.
        for first, stop in (("/// The files that a program was read from besides", "/// A program with the files of its namespaces"),
                            ("    fn note_read(", "    /// A namespace holds at most one module")):
            linkage = swap(linkage, excerpt(linkage, first, stop), "").replace("\n\n\n", "\n\n")
        linkage = linkage.replace("impl SourceGraph<'_> {\n\n", "impl SourceGraph<'_> {\n")
        for old, new in (("max, false, None)?;", "max, false)?;"),
                         ("MAX_NOMINAL_MODULE_BYTES, true, None)?;", "MAX_NOMINAL_MODULE_BYTES, true)?;"),
                         ("    reads: Option<&mut Reads>,\n", ""),
                         ("    reads: Option<&'a mut Reads>,\n", ""),
                         ("        reads,\n", ""),
                         ("                self.note_read(&file.path, Some(&file.source));\n", ""),
                         ("            let source = load_bounded(&path, self.module_bytes);\n"
                          "            self.note_read(&path, source.as_deref().ok());\n"
                          "            let source = source?;",
                          "            let source = load_bounded(&path, self.module_bytes)?;")):
            linkage = swap(linkage, old, new)
    linkage = swap(linkage, "            let source = load_bounded(&path, self.module_bytes)?;",
                   "            let source = load_bounded(&path, self.module_bytes)?;\n" + controls)
    for name in ("shared_names", "published_names"):
        linkage=linkage.replace("crate::nominal_frontend::" + name, "crate::frontend::nominal::" + name)
    linkage=linkage.replace('include_str!("../stdlib/', 'include_str!("../../../stdlib/')
    write("src/module_link.rs", linkage)

    write("src/module_names.rs", read("src/module_names.rs"))
    if "SHARED_UNITS" in linkage:
        # Programs can import every file of this repository's own shared lock.
        write("src/shared_unit_table.rs", read("src/shared_unit_table.rs"))
        write("build.rs", '#[path = "src/shared_unit_table.rs"]\nmod shared_unit_table;\n\n'
              'fn main() {\n    shared_unit_table::write(std::path::Path::new("../.."));\n}\n')
    if "mod import_statement;" in linkage:
        write("src/import_statement.rs", read("src/import_statement.rs"))

    cli = read("src/main.rs")
    source_open = excerpt(cli, "// Resolve source paths through openat directory descriptors",
                           "\nfn has_pure_lane_syntax(" if "\nfn has_pure_lane_syntax(" in cli
                           else "\n// Only trusted native scalar programs")
    lib = """//! Source-only nominal graph frontend, pinned from the Atto Cranelift compiler.
//! Native backends independently lower the checked source graph.
mod frontend;
mod functional_pipelines;
mod module_link;
mod module_names;

pub use frontend::nominal::{
    ActorSignature, ActorStateField, Binary, DoubleOp, Function, HttpOp, Instruction, ProcessOp,
    Program, Ty, Unary, Value, parse,
};
pub use functional_pipelines::{LinkedImportKind, LinkedUnit};

use std::io::Read;
use std::path::Path;

/// Parse the actual declared .atto package graph. The entry and every linked
/// module are bounded, no-follow admitted and checked by the typed source reader.
pub fn parse_file(path: &Path) -> Result<Program, String> {
    compile_graph(path, parse)
}

/// A program of one file, for tools that do not follow imports.
pub fn read_single_file(path: &Path) -> Result<String, String> {
    let (source, body, _) = read_graph(path)?;
    if body != source {
        return Err("E_COVERAGE_UNSUPPORTED: imported modules are not instrumented".into());
    }
    Ok(source)
}

/// A refused program is compiled again with the files of its namespaces that
/// declare the names it uses without an import, if there are any.
fn compile_graph<T>(
    path: &Path,
    compile: impl Fn(&str, &[LinkedUnit]) -> Result<T, String>,
) -> Result<T, String> {
    let (source, body, imports) = read_graph(path)?;
    let error = match compile(&body, &imports) {
        Ok(program) => return Ok(program),
        Err(error) => error,
    };
    match module_link::load_with_namespaces(path, &source) {
        Ok(None) => Err(error),
        Ok(Some(program)) => compile(&program.body, &program.units).map_err(|error| {
            let files: Vec<_> = program
                .siblings
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            format!("{error}\\nalso read for the namespace: {}", files.join(", "))
        }),
        Err(other) => Err(format!(
            "{error}\\nlooking for other files of the namespace: {other}"
        )),
    }
}

/// The source of the entry, and its body and units.
fn read_graph(path: &Path) -> Result<(String, String, Vec<LinkedUnit>), String> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("atto") {
        return Err("E_NOMINAL_SOURCE: canonical .atto source required".into());
    }
    let file = open_source_file(path)?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("source exceeds 1 MiB limit".into());
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| "source is not valid UTF-8")?;
    frontend::reject_source_unicode_controls(source)?;
    let (body, imports) = if let Some(header) = module_link::source_with_import_header(source)? {
        module_link::load_nominal_linked_units(path, header)?
    } else {
        (source.to_owned(), Vec::new())
    };
    Ok((source.to_owned(), body, imports))
}

"""
    if "pub(crate) fn check(source:" in nominal:
        lib = lib.replace("Ty, Unary, Value, parse,", "Ty, Unary, Value, check, parse,")
        lib += """/// Validate a declaration-only unit through the same package graph and
/// complete source ownership/type checker, without fabricating an entry.
pub fn check_file(path: &Path) -> Result<(), String> {
    compile_graph(path, check)
}

"""
    if "pub(crate) fn borrow_report(" in nominal:
        lib += """/// Report the same checked single-file ownership graph over authenticated source bytes.
pub fn borrow_report_file(path: &Path, compiler_git_sha: &str, digest: impl Fn(&[u8]) -> String) -> Result<String, String> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("atto") {
        return Err("canonical .atto source required".into());
    }
    let mut bytes = Vec::new();
    open_source_file(path)?.take(65537).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
    let source = std::str::from_utf8(&bytes).map_err(|_| "invalid source UTF-8")?;
    if module_link::source_with_import_header(source)?.is_some() {
        return Err("borrow report currently requires a single-file source graph".into());
    }
    frontend::nominal::borrow_report(source, path.to_str().ok_or("invalid source path")?,
        &digest(&bytes), compiler_git_sha, "llvm")
}

"""
    # ProcessOp was added by the upstream nominal profile; an older pin has no
    # process primitives, in which case avoid a fabricated public type.
    if "pub(crate) enum ProcessOp" not in nominal:
        lib = lib.replace("Instruction, ProcessOp,", "Instruction,")
    if "pub(crate) const ERROR_SCHEMA" in nominal:
        lib = lib.replace("ActorSignature, ActorStateField,", "ERROR_SCHEMA, ActorSignature, ActorStateField,")
    if "pub(crate) use cli::" in nominal:
        lib = lib.replace("ERROR_SCHEMA, ActorSignature,", "ERROR_SCHEMA, IO_ERROR_SCHEMA, DB_ERROR_SCHEMA, SELECT_RESULT_SCHEMA, CliOp, ActorSignature,")
    if "pub(crate) enum SupervisorSelection" in nominal:
        lib = lib.replace("CliOp,", "CliOp, SupervisorSelection,", 1)
    if "pub(crate) use nio::" in nominal:
        lib = lib.replace("HttpOp,", "HttpOp, BytesOp, NioOp, NIO_PAIR_SCHEMA,", 1)
    if "pub(crate) enum LoopScratch" in nominal:
        lib = lib.replace("Instruction, StreamStage,", "Instruction, LoopScratch, StreamStage,") if "Instruction, StreamStage," in lib else lib.replace("Instruction,", "Instruction, LoopScratch,", 1)
    if "pub(crate) struct FlatShape" in nominal:
        lib = lib.replace("Function, HttpOp,", "Function, FlatShape, HttpOp,")
    if "pub(crate) use generic_actor::" in nominal:
        lib = lib.replace("ActorSignature, ActorStateField,", "ActorValueShape, GenericActorSignature, MAIL_SCHEMA, REPLY_ERROR_SCHEMA, REQUEST_ERROR_SCHEMA, ActorSignature, ActorStateField,")
        if "ActorProtocol, ActorValueLayout" in nominal:
            lib = lib.replace("ActorValueShape,", "ActorProtocol, ActorValueLayout, ActorValueShape,", 1)
        if "PIPE_ERROR_SCHEMA, PipeActorSignature" in nominal:
            lib = lib.replace("MAIL_SCHEMA,", "MAIL_SCHEMA, PIPE_ERROR_SCHEMA, PipeActorSignature,", 1)
        if "pub(crate) const RESULT_SCHEMAS" in nominal:
            lib = lib.replace("PIPE_ERROR_SCHEMA,", "PIPE_ERROR_SCHEMA, RESULT_SCHEMAS,", 1)
    if "pub(crate) use mail::{MailActorProgram, MailActorSignature, SEND_ERROR_SCHEMA, STATE_TEXT_ARRAY}" in nominal:
        lib = lib.replace("Function,", "Function, MailActorProgram, MailActorSignature, SEND_ERROR_SCHEMA, STATE_TEXT_ARRAY,", 1)
    if "ERROR_HAS_FIELDS" in nominal:
        lib = lib.replace("ERROR_SCHEMA,", "ERROR_SCHEMA, ERROR_HAS_FIELDS,", 1)
    if "TrapLayers" in nominal:
        lib = lib.replace("Instruction,", "Instruction, TrapLayers,", 1)
    if "pub(crate) use migration::{MailDefault, MailField}" in nominal:
        lib = lib.replace("Function,", "Function, MailDefault, MailField,", 1)
    if "pub(crate) fn loop_can_exit" in nominal:
        lib = lib.replace("Unary, Value,", "Unary, Value, loop_can_exit,", 1)
    if "pub(crate) use stream::StreamStage" in nominal:
        lib = lib.replace("Instruction,", "Instruction, StreamStage,", 1)
    if "pub(crate) struct TaskSignature" in nominal:
        lib = lib.replace("Program, Ty,", "Program, TaskSignature, Ty,")
    if "CoverSite" in nominal and "actor_sites" in nominal:
        lib = lib.replace("Binary,", "Binary, CoverSite,", 1)
        lib = lib.replace("Unary, Value,", "Unary, Value, actor_sites,", 1).replace(" parse,\n", " parse, parse_covered,\n", 1)
    if "pub(crate) use messages::{actor_messages, actor_outside};" in nominal:
        lib = lib.replace("Value, actor_sites,", "Value, actor_messages, actor_outside, actor_sites,", 1)
    # The WebAssembly compiler in atto-source.rs uses a copy of this crate and needs these.
    if "pub(crate) use interface::{ActorInterface, ActorKind, ActorType}" in nominal:
        lib = lib.replace("ActorSignature, ActorStateField,", "ActorInterface, ActorKind, ActorSignature, ActorStateField, ActorType,", 1)
    write("src/lib.rs", lib + source_open)

    tracked_sources.extend(library_paths)

    blobs = [(path, git("rev-parse", commit + ":" + path).strip()) for path in tracked_sources]
    body = f"""# Source frontend provenance

Source repository: `atto-lang/atto-source.cranelift` (authorized local Git checkout).
Pinned source commit: `{commit}`.
Pinned source tree: `{tree}`.

This source-only crate carries the checked nominal AST, type and ownership graph,
HTTP capability declarations, and validated source package graph resolver.
The LLVM backend has independent LLVM code generation and native runtime
lowering; this crate imports no Cranelift code generator, object writer, or JIT.

Changes from the pinned sources are limited to public visibility for the typed
frontend interface, extraction of the required lexer/source graph definitions,
removal of scalar backend-only linkage entry points, and provision of
`parse_file(&Path)` using the original bounded/no-follow reader and full
source Unicode control admission. Compiler-owned library source bytes are
verified against the pinned frontend and embedded from the canonical root
standard library tracked in `vendor/atto-stdlib/lock.json`.

| Upstream path | Git blob |
| --- | --- |
"""
    body += "\n".join(f"| `{path}` | `{blob}` |" for path, blob in blobs) + "\n"
    if args.alloc_string_source:
        allocation = compiler_root / "stdlib/alloc/string.atto"
        if allocation.is_file():
            digest = hashlib.sha256(allocation.read_bytes()).hexdigest()
            body += (f"\nThe allocation String source matches atto-common-source "
                     f"`{args.alloc_string_source}`, SHA-256 `{digest}`.\n")
    source_argument = (" --alloc-string-source " + args.alloc_string_source
                       if args.alloc_string_source else "")
    if args.json_text_source:
        json_source = compiler_root / "stdlib/std/json_text_object.atto"
        if json_source.is_file():
            digest = hashlib.sha256(json_source.read_bytes()).hexdigest()
            body += (f"\nThe JSON text object source matches atto-common-source "
                     f"`{args.json_text_source}`, SHA-256 `{digest}`.\n")
            source_argument += " --json-text-source " + args.json_text_source
    body += ("\nAfter synchronizing the root shared-library lock, reproducibly refresh using an authorized local source checkout:\n\n"
             "    python3 tools/sync_from_cranelift.py /path/to/atto-source.cranelift "
             f"{commit} .{source_argument}\n\n"
             "Use the standalone Cargo manifest for graph and linker tests. This check "
             "does not assert that a backend emitted or executed native code.\n")
    write("UPSTREAM.md", body)


if __name__ == "__main__":
    main()
