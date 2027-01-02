//! A program imports the files of atto-common-source by their names there
//! (src/shared_units.rs). Every pinned file is either importable or listed here.
use atto_compiler::{compile, library::expand};
use std::{collections::BTreeSet, fs};

/// Files this compiler cannot compile yet. Most have a class in a module, an
/// array in a class field, or a generic Result. The class compiler in
/// `nominal/` takes them. Remove a name here when its file moves to src/shared_units.rs.
const NOT_YET: &[&str] = &[
    "actor/actor_heap", "actor/code_lease", "actor/deployment", "alloc/allocator", "alloc/arc", "alloc/array_with", "alloc/bigint",
    "alloc/bitset", "alloc/box", "alloc/byte_array", "alloc/byte_region", "alloc/callable", "alloc/dag_plan",
    "alloc/decimal", "alloc/deque", "alloc/drop", "alloc/incremental/zset_int",
    "alloc/io_copy", "alloc/linked_list", "alloc/map", "alloc/net/http", "alloc/option_with",
    "alloc/path_lexical", "alloc/perf_trace_buffer", "alloc/policy/vec", "alloc/pool", "alloc/replay_stream",
    "alloc/result_with", "alloc/secure", "alloc/set", "alloc/slab", "alloc/small_ascii_builder", "alloc/spans", "alloc/string",
    "alloc/string_builder", "alloc/string_methods", "alloc/text", "alloc/text_convert", "alloc/text_fmt", "alloc/weak",
    "core/byte_ops", "core/collection", "core/convert",
    "core/incremental/single_key_transaction", "core/int_methods", "core/io", "core/iter", "core/measure",
    "core/ordering", "core/property", "core/tensor", "core/types", "std/assert", "std/async_io", "std/buffer", "std/collections", "std/env",
    "std/fs", "std/fs_path_policy", "std/future", "std/future_with", "std/http", "std/http_wire", "std/json", "std/json_text_object", "std/log_buffer",
    "std/metrics", "std/observable", "std/otlp", "std/perf", "std/policy/io", "std/reflect", "std/stream", "std/stream_io",
    "std/string_builder", "std/test_assert", "std/time", "std/timer", "std/zorde",
];

fn names(text: &str, before: &str, after: &str) -> BTreeSet<String> {
    text.lines().filter_map(|line| line.trim().strip_prefix(before)?.strip_suffix(after))
        .map(str::to_owned).collect()
}

fn embedded() -> BTreeSet<String> {
    names(&fs::read_to_string("src/shared_units.rs").unwrap(), "\"", "\",")
}

/// The module an import of this file names: its own, or else the file's name.
fn module(unit: &str) -> String {
    let source = fs::read_to_string(format!("vendor/atto-stdlib/upstream/stdlib/{unit}.atto")).unwrap();
    source.lines().find_map(|line| {
        let at = line.find("module ").filter(|at| matches!(line[..*at].trim(),
            "define" | "define pub" | "pub define"))?;
        line[at + 7..].split_whitespace().next().map(str::to_owned)
    }).unwrap_or_else(|| unit.rsplit('/').next().unwrap().to_owned())
}

#[test]
fn every_pinned_file_is_importable_or_listed() {
    let pinned = names(&fs::read_to_string("vendor/atto-stdlib/lock.json").unwrap(),
        "\"source\": \"stdlib/", ".atto\",");
    let mut known = embedded();
    for name in NOT_YET {
        assert!(known.insert((*name).to_owned()), "{name} is embedded, so remove it from NOT_YET");
    }
    assert_eq!(pinned, known);
}

#[test]
fn every_embedded_file_compiles_as_an_import() {
    for unit in embedded() {
        let source = format!("import module {} from \"atto.{unit}\";\npub fnc main(): int {{ return 42; }}\n", module(&unit));
        if let Err(error) = compile(&source) { panic!("{unit}: {error:?}"); }
    }
}

#[test]
fn a_file_in_a_folder_has_three_spellings() {
    for import in [
        "import module tcp_policy from \"atto.core/net/tcp_policy\";",
        "import module tcp_policy from core.net.tcp_policy;",
        "import module tcp_policy from \"core.net.tcp_policy\";",
        // The name this compiler used first.
        "import module tcp_policy from \"atto.core/tcp_policy\";",
    ] {
        compile(&format!("{import}\npub fnc main(): int {{ return 42; }}\n")).unwrap_or_else(|e| panic!("{import}: {e:?}"));
    }
}

#[test]
fn two_files_of_one_name_are_two_modules() {
    // alloc/reactive imports core/reactive.
    let source = "import module reactive from \"atto.alloc/reactive\";\npub fnc main(): int { if reactive.reactive_can_grow(1, 2, 3, 9) { return 42; } return 0; }\n";
    compile(source).unwrap();
    let linked = expand(source).unwrap();
    assert!(linked.contains("define module reactive as"), "{linked}");
    assert!(linked.contains("define module alloc_reactive as"), "{linked}");
}

#[test]
fn errors_name_the_file() {
    for (import, expected) in [
        ("import module map from \"atto.alloc/map\";", "unknown compiler-owned atto.alloc module 'atto.alloc/map'"),
        ("import fnc f from \"atto.core/nothing\";", "unknown compiler-owned atto.core module 'atto.core/nothing'"),
        ("import module process_policy from \"atto.core/process_policy\";", "library file 'atto.core/process_policy' has the module 'ProcessPolicy'"),
        ("import module x from \"atto.core/../x\";", "unknown compiler-owned atto.core module"),
    ] {
        let error = compile(&format!("{import}\npub fnc main(): int {{ return 42; }}\n")).unwrap_err();
        assert!(format!("{error:?}").contains(expected), "{import}: {error:?}");
    }
}
