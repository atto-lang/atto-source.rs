//! Files of atto-common-source that this compiler embeds, by their name there.
//! The text is the exact upstream file that `vendor/atto-stdlib/lock.json` pins.
//! `tests/shared_library_import.rs` compiles every one of them and lists the rest.
//! `tests/shared_library_pack.rs` reads the list below and packs the files: one
//! name per line, in order.
use std::sync::OnceLock;

/// The file's name and its text. The first call unpacks all files, once per process.
pub(crate) fn find(name: &str) -> Option<(&'static str, &'static str)> {
    static TEXT: OnceLock<String> = OnceLock::new();
    let at = NAMES.binary_search(&name).ok()?;
    let text = TEXT.get_or_init(|| String::from_utf8(crate::unpack::unpack(include_bytes!("shared_units.packed")))
        .expect("the library files are UTF-8"));
    // A zero byte ends each file.
    Some((NAMES[at], text.split('\0').nth(at)?))
}

/// In name order, for example "core/net/tcp_policy".
const NAMES: &[&str] = &[
    "actor/actor_result_policy",
    "actor/perf_ids",
    "actor/policy",
    "alloc/arena",
    "alloc/bounds",
    "alloc/contracts",
    "alloc/data_pool",
    "alloc/db_pool",
    "alloc/dense_index",
    "alloc/heap",
    "alloc/layout_advice",
    "alloc/layout_policy",
    "alloc/net/udp_stream_budget",
    "alloc/policy/arena_lifecycle",
    "alloc/reactive",
    "alloc/region",
    "alloc/stats",
    "alloc/task",
    "alloc/vec",
    "core/aligned",
    "core/arena_plan",
    "core/ascii",
    "core/atomic",
    "core/backoff",
    "core/bits",
    "core/borrow_admission",
    "core/borrow_ranges",
    "core/budget_growth_v2",
    "core/byte_bounds",
    "core/byte_budget",
    "core/canary_control",
    "core/capacity_plan",
    "core/cell",
    "core/cmp",
    "core/coordination",
    "core/counter_math",
    "core/dag",
    "core/deploy_receipt",
    "core/deploy_route",
    "core/deploy_upgrade",
    "core/distributed/delivery",
    "core/error",
    "core/fmt",
    "core/fp64_storage",
    "core/hash",
    "core/html_text_width_v1",
    "core/identity",
    "core/incremental/count_delta",
    "core/incremental/preflight",
    "core/incremental_scalar",
    "core/index_bounds",
    "core/integer",
    "core/math",
    "core/mem",
    "core/net/pool_expiry_policy",
    "core/net/tcp_policy",
    "core/net/udp",
    "core/num",
    "core/option",
    "core/perf_ids",
    "core/perf_policy",
    "core/policy/admission_deadline_policy",
    "core/policy/arena_limits",
    "core/policy/cpu_budget_policy",
    "core/policy/http_response_phase_policy",
    "core/policy/mem",
    "core/policy/region_policy",
    "core/policy/sync",
    "core/policy/task_parallel_policy",
    "core/policy/telemetry",
    "core/process_policy",
    "core/ptr",
    "core/quic",
    "core/random_philox",
    "core/random_range",
    "core/range",
    "core/reactive",
    "core/reconcile_policy",
    "core/result",
    "core/shard_route",
    "core/size_math",
    "core/slice",
    "core/slice_edit",
    "core/stream_watermarks",
    "core/strided_ranges",
    "core/string_growth",
    "core/time_index_aligned_layout",
    "core/time_index_fenwick_update",
    "core/time_index_partition",
    "core/time_index_positions",
    "core/time_index_rank4",
    "core/time_index_segment_range",
    "core/time_index_segment_ranges",
    "core/time_index_storage_sizing",
    "core/time_index_strided_storage",
    "core/time_index_tree_coordinates",
    "core/timeseries_bounds",
    "core/transaction_policy",
    "core/u32_endian",
    "core/unicode",
    "core/utf8_width_v1",
    "core/websocket",
    "core/zorde",
    "core/zset_weights",
    "std/compute",
    "std/crypto",
    "std/crypto_envelope",
    "std/fs_api_policy",
    "std/fs_io_policy",
    "std/fs_text_policy",
    "std/http_response_policy",
    "std/io",
    "std/log",
    "std/net/http3_frames",
    "std/net/http_policy",
    "std/net/quic_varint",
    "std/path_posix",
    "std/path_windows",
    "std/reactive",
    "std/thread",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_has_its_exact_upstream_text() {
        assert!(NAMES.windows(2).all(|pair| pair[0] < pair[1]), "the list must be in name order");
        for name in NAMES {
            let upstream = std::fs::read_to_string(format!("vendor/atto-stdlib/upstream/stdlib/{name}.atto")).unwrap();
            assert!(find(name) == Some((*name, upstream.as_str())), "{name}");
        }
        assert!(find("core/no_such_file").is_none());
    }
}
