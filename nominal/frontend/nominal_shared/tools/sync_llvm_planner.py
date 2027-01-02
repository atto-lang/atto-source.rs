#!/usr/bin/env python3
"""Refresh the LLVM SSA planner from an exact authorized source checkout.

This copies checked graph construction only. The LLVM backend's verifier,
module collector, target IR emitter, sanitizer option, and CLI remain local.
The selected typed source extraction and planner must reference the same SHA.
"""
import argparse
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[3]
FILES = ("nominal_native.rs", "nominal_http_native.rs", "nominal_http_program.rs")


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise SystemExit(f"upstream planner changed expected boundary: {old[:80]}")
    return text.replace(old, new)


def adapt_native(text, commit):
    # Cranelift writes objects through a small module of its own, which can add
    # the hooks of a fuzzer. This backend has IrModule in that place.
    wrapper = '#[path = "nominal_module.rs"]\nmod object;\n'
    if wrapper in text:
        text = replace_once(text, wrapper, "")
        text = replace_once(text, "use cranelift_object::ObjectBuilder;\n", "")
        text = replace_once(text, "use object::IrModule;", "use crate::nominal_llvm_ir::IrModule;")
    text = replace_once(text, "//! Independent native code generation for the synchronous nominal graph.",
                        f"//! Nominal graph SSA planning pinned from atto-source.cranelift {commit[:12]}.")
    text = replace_once(text, "pub(crate) fn emit(program: &Program) -> Result<Vec<u8>, String> {", """pub(crate) fn emit(program: &Program) -> Result<String, String> {
    emit_with_address_sanitizer(program, false)
}

pub(crate) fn emit_with_address_sanitizer(program: &Program, sanitize_address: bool) -> Result<String, String> {""")
    # The host ISA and object writer belong to Cranelift alone.
    native_start = text.index("fn object_module() -> Result<IrModule, String> {")
    native_end = text.index("\n}\n\n", native_start) + 3
    text = text[:native_start] + text[native_end:]
    text = replace_once(text, "let mut module = object_module()?;", "let mut module = IrModule::new();")
    # Objects for debugging and with counters have their own files, which use emit_with below.
    mail = '#[path = "nominal_mail_native.rs"]\nmod mail;\n'
    text = replace_once(text, mail, '#[path = "nominal_actor_sites.rs"]\npub(crate) mod actor_sites;\n'
                        '#[path = "nominal_counted.rs"]\npub(crate) mod counted;\n' + mail)
    # How Cranelift writes those objects.
    counted = text.index("/// The object of a program from `parse_covered`.")
    text = text[:counted] + text[text.index("fn emit_with<'a>(", counted):]
    text = text.replace("    module.close()?;\n", "")
    # The ordinary program goes through emit_with here, and it may have event-sourced actors.
    durable = text.find("    if program.uses_durable_calls {", text.index("fn emit_with<'a>("))
    if durable >= 0:
        text = text[:durable] + text[text.index("\n    }\n", durable) + 7:]
    text = replace_once(text, "emit_with(program, |_| Ok(Counters::Refused))",
                        "emit_with(program, sanitize_address, |_| Ok(Counters::Refused))")
    text = replace_once(text, "fn emit_with<'a>(\n    program: &Program,\n", "fn emit_with<'a>(\n    program: &Program,\n    sanitize_address: bool,\n")
    text = replace_once(text, "DataId>, String>,\n) -> Result<Vec<u8>, String> {", "DataId>, String>,\n) -> Result<String, String> {")
    for counter in ("count_to(builder, base, counter, CALLS_MAX);", "count_hit(self.builder, base, counter);"):
        text = replace_once(text, "crate::linked_native::" + counter, "counted::" + counter)
    return replace_once(text, "module.finish().emit().map_err(|e| e.to_string())", "module.finish_llvm(sanitize_address)")


def adapt_program(text):
    # The source graph toolchain uses Rust 2024 let chains. The existing
    # LLVM production CLI remains on Rust 2021, with equivalent guards.
    old = """if self.lane_callback
            && let (Some(context), Some(arrays)) =
                (self.lower.array_context, &self.lower.imports.arrays)
        {
            end_array_scratch(self.lower.builder, arrays, context);
        }"""
    new = """if self.lane_callback {
            if let (Some(context), Some(arrays)) = (self.lower.array_context, &self.lower.imports.arrays) {
                end_array_scratch(self.lower.builder, arrays, context);
            }
        }"""
    if old in text:
        text = replace_once(text, old, new)
    text = text.replace("if self.task_result.is_some()\n            && let Some(v2) = &self.lower.imports.v2",
                        "if let (true, Some(v2)) = (self.task_result.is_some(), &self.lower.imports.v2)")
    text = text.replace("if let Some(arrays) = array_context\n        && task.layout.is_none()",
                        "if let (Some(arrays), true) = (array_context, task.layout.is_none())")
    text = text.replace("if invocation.is_some()\n        && let Some(context) = array_context",
                        "if let (true, Some(context)) = (invocation.is_some(), array_context)")
    text = text.replace("if !persistent && let (Some(arrays), Some(context)) = (&failure_arrays, array_context)",
                        "if let (false, Some(arrays), Some(context)) = (persistent, &failure_arrays, array_context)")
    text = text.replace("if let Guest::Cli(op @ (CliOp::ChannelRead | CliOp::ChannelWrite), args) = pending.as_ref()\n            && let Some(probe) = self.lower.imports.channel_probe",
                        "if let (Guest::Cli(op @ (CliOp::ChannelRead | CliOp::ChannelWrite), args), Some(probe)) = (pending.as_ref(), self.lower.imports.channel_probe)")
    text = text.replace("crate::functional_pipelines::{LinkedImportKind, LinkedUnit}", "crate::nominal_frontend::{LinkedImportKind, LinkedUnit}")
    text = text.replace("checked_state_loan_and_timer_emit_real_native_object", "checked_state_loan_and_timer_emit_llvm_ir")
    return text.replace('let object = super::super::emit(&program).expect("native actor object");\n        assert!(object.len() > 1000);', '''let llvm = super::super::emit(&program).expect("native actor LLVM IR");
        assert!(llvm.contains("define i64 @oreslang_source_http_main_init"));
        assert!(llvm.contains("@oreslang_source_actor_frame_http_suspend_timer"));''')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("commit")
    args = parser.parse_args()
    def git(*arguments):
        return subprocess.check_output(["git", "-C", str(args.checkout), *arguments], text=True).strip()
    commit = git("rev-parse", args.commit + "^{commit}")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        parser.error("an exact source commit is required")
    source_witness = (ROOT / "frontend/nominal_shared/UPSTREAM.md").read_text()
    if commit not in source_witness:
        raise SystemExit("sync the matching source-only frontend before refreshing the planner")
    blobs = {}
    files = list(FILES)
    for candidate in ("nominal_cli_native.rs", "nominal_actor_native.rs", "nominal_actor_v2_native.rs", "nominal_control_native.rs", "nominal_mail_native.rs", "nominal_mail_schema_native.rs", "nominal_task_native.rs", "nominal_nio_native.rs", "nominal_thread_native.rs", "nominal_array_lifetime.rs", "nominal_array_programs.rs"):
        probe = subprocess.run(["git", "-C", str(args.checkout), "cat-file", "-e", f"{commit}:src/{candidate}"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if probe.returncode == 0:
            files.append(candidate)
    for name in files:
        upstream = subprocess.check_output(["git", "-C", str(args.checkout), "show", f"{commit}:src/{name}"], text=True)
        blobs[name] = git("rev-parse", f"{commit}:src/{name}")
        text = upstream.replace("ObjectModule", "IrModule")
        text = text.replace("use cranelift_codegen::settings::{self, Configurable};\n", "")
        text = text.replace("Module, default_libcall_names", "").replace("Linkage, };", "Linkage};")
        text = text.replace("use cranelift_object::{ObjectBuilder, IrModule};", "use crate::nominal_llvm_ir::IrModule;")
        if name == "nominal_native.rs":
            text = adapt_native(text, commit)
        elif name == "nominal_http_program.rs":
            text = adapt_program(text)
        elif name == "nominal_actor_v2_native.rs":
            text = text.replace("if let Some(generic) = &actor.generic\n            && generic.v2",
                                "if let Some(generic) = actor.generic.as_ref().filter(|generic| generic.v2)")
        if "cranelift_object" in text or "cranelift_native" in text or "module.finish().emit()" in text:
            raise SystemExit("unexpected target code generation in planner")
        destination = ROOT / "src" / name
        destination.write_text(text)
        subprocess.run(["rustfmt", "--edition", "2021", "--config", "skip_children=true", str(destination)], check=True)
    descriptor = git("rev-parse", f"{commit}:src/http_actor_native.rs")
    doc_path = ROOT / "frontend/nominal_shared/LLVM_GRAPH.md"
    doc = doc_path.read_text()
    doc = re.sub(r"`[0-9a-f]{40}` \(tree\n`[0-9a-f]{40}`\)", f"`{commit}` (tree\n`{git('rev-parse', commit + '^{tree}')}`)", doc, count=1)
    for name, blob in blobs.items():
        pattern = rf"(`src/{re.escape(name)}` \| `)[0-9a-f]{{40}}(`)"
        if re.search(pattern, doc):
            doc = re.sub(pattern, rf"\g<1>{blob}\2", doc, count=1)
        else:
            table = "| `src/http_actor_native.rs` (descriptor subsection)"
            doc = doc.replace(table, f"| `src/{name}` | `{blob}` |\n" + table)
    expected_descriptor = re.search(r"`src/http_actor_native.rs` \(descriptor subsection\) \| `([0-9a-f]{40})`", doc)
    if not expected_descriptor or expected_descriptor.group(1) != descriptor:
        raise SystemExit("HTTP descriptor upstream changed: review and update the local descriptor subsection")
    doc_path.write_text(doc)
    print(f"SYNC_LLVM_PLANNER={commit}")

if __name__ == "__main__":
    main()
