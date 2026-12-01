//! Bounded trace receipt checker; observed ordering is not runtime certification.
#[path = "../../../tests/actor_trace_typed_lifecycle_model.rs"]
mod model;

use model::{Counts, Event, Kind};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;

const CONTRACT: &str = include_str!("../../../contracts/actor-trace-v2.json");
const MAX_BYTES: usize = 8_000_000;
const MAX_UINT: u64 = (1 << 53) - 1;
const BACKENDS: &[&str] = &[
    "java",
    "llvm",
    "net",
    "rust",
    "wasm",
    "forge",
    "attomq",
    "reference",
];
const SUBJECTS: &[&str] = &["compiled_atto_guest", "runtime_host", "reference_model"];
const EMISSIONS: &[&str] = &[
    "online_linearization_points",
    "reconstructed_after_quiescence",
];
const BASE: &[&str] = &["seq", "kind", "actor_id", "generation"];
const EVENTS: &[(&str, &[&str])] = &[
    ("actor_spawn", &["serial"]),
    ("send_accept", &["message_id"]),
    ("receive_start", &["message_id", "receiver_id"]),
    ("receive_complete", &["message_id", "receiver_id"]),
    ("message_discard", &["message_id"]),
    ("control_admit", &[]),
    ("control_dispatch", &[]),
    ("critical_read_enter", &["receiver_id"]),
    ("critical_read_exit", &["receiver_id"]),
    ("critical_write_enter", &["receiver_id"]),
    ("critical_write_exit", &["receiver_id"]),
    ("actor_close", &[]),
    ("actor_retire", &[]),
];

// Value's default object decoding can silently overwrite a duplicate key.
// Decode recursively with an explicit unique-key invariant instead.
struct Unique(Value);
struct UniqueVisitor;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(UniqueVisitor)
    }
}
impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value with unique object keys")
    }
    fn visit_bool<E: de::Error>(self, b: bool) -> Result<Unique, E> {
        Ok(Unique(Value::Bool(b)))
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> Result<Unique, E> {
        Ok(Unique(Value::Number(n.into())))
    }
    fn visit_i64<E: de::Error>(self, n: i64) -> Result<Unique, E> {
        Ok(Unique(Value::Number(n.into())))
    }
    fn visit_f64<E: de::Error>(self, n: f64) -> Result<Unique, E> {
        Number::from_f64(n)
            .map(|v| Unique(Value::Number(v)))
            .ok_or_else(|| E::custom("nonfinite number"))
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<Unique, E> {
        Ok(Unique(Value::String(s.to_owned())))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
        let mut v = Vec::new();
        while let Some(Unique(x)) = a.next_element::<Unique>()? {
            v.push(x);
        }
        Ok(Unique(Value::Array(v)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
        let mut m = Map::new();
        while let Some((key, Unique(value))) = a.next_entry::<String, Unique>()? {
            if m.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate JSON field"));
            }
        }
        Ok(Unique(Value::Object(m)))
    }
}
fn parse(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_BYTES {
        return Err("trace byte budget exceeded".into());
    }
    serde_json::from_slice::<Unique>(bytes)
        .map(|v| v.0)
        .map_err(|e| e.to_string())
}
fn object<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, String> {
    let m = v.as_object().ok_or("expected JSON object")?;
    if m.len() != keys.len() || keys.iter().any(|k| !m.contains_key(*k)) {
        return Err("wrong object fields".into());
    }
    Ok(m)
}
fn string(v: &Value) -> Result<&str, String> {
    v.as_str().ok_or_else(|| "expected string".into())
}
fn uint(v: &Value, zero: bool) -> Result<u64, String> {
    v.as_u64()
        .filter(|&n| n <= MAX_UINT && (zero || n > 0))
        .ok_or_else(|| "invalid unsigned integer".into())
}
fn intern(v: &Value, table: &mut BTreeMap<String, u64>) -> Result<u64, String> {
    let s = string(v)?;
    let b = s.as_bytes();
    if b.is_empty()
        || b.len() > 128
        || !b[0].is_ascii_alphanumeric()
        || !b
            .iter()
            .all(|x| x.is_ascii_alphanumeric() || b"._:@#-".contains(x))
    {
        return Err("invalid identifier".into());
    }
    let next = table.len() as u64 + 1;
    Ok(*table.entry(s.to_owned()).or_insert(next))
}
fn member(v: &Value, allowed: &[&str]) -> Result<(), String> {
    if allowed.contains(&string(v)?) {
        Ok(())
    } else {
        Err("unknown producer value".into())
    }
}
fn verify(v: &Value) -> Result<Counts, String> {
    let root = object(v, &["schema", "complete", "producer", "events"])?;
    if root["schema"] != "atto.actor-trace.v2" || root["complete"] != true {
        return Err("wrong schema or incomplete trace".into());
    }
    let p = object(&root["producer"], &["backend", "subject", "emission"])?;
    member(&p["backend"], BACKENDS)?;
    member(&p["subject"], SUBJECTS)?;
    member(&p["emission"], EMISSIONS)?;
    if (p["backend"] == "reference") != (p["subject"] == "reference_model")
        || (p["subject"] == "compiled_atto_guest"
            && p["emission"] == "reconstructed_after_quiescence")
    {
        return Err("incompatible producer tier".into());
    }
    let rows = root["events"].as_array().ok_or("events must be array")?;
    if rows.is_empty() || rows.len() > 100_000 {
        return Err("event budget exceeded or vacuous trace".into());
    }
    let mut actors = BTreeMap::new();
    let mut messages = BTreeMap::new();
    let mut receivers = BTreeMap::new();
    let mut typed = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let name = string(row.get("kind").ok_or("missing kind")?)?;
        let fields = EVENTS
            .iter()
            .find(|e| e.0 == name)
            .ok_or("unknown event kind")?
            .1;
        let keys: Vec<_> = BASE.iter().chain(fields.iter()).copied().collect();
        let m = object(row, &keys)?;
        if uint(&m["seq"], true)? != i as u64 {
            return Err("noncontiguous sequence".into());
        }
        let actor = intern(&m["actor_id"], &mut actors)?;
        let generation = uint(&m["generation"], false)?;
        let msg = if fields.contains(&"message_id") {
            intern(&m["message_id"], &mut messages)?
        } else {
            0
        };
        let rid = if fields.contains(&"receiver_id") {
            intern(&m["receiver_id"], &mut receivers)?
        } else {
            0
        };
        use Kind::*;
        let kind = match name {
            "actor_spawn" => Spawn(m["serial"].as_bool().ok_or("serial must be boolean")?),
            "send_accept" => Send(msg),
            "receive_start" => Start(msg, rid),
            "receive_complete" => Finish(msg, rid),
            "message_discard" => Discard(msg),
            "control_admit" => Admit,
            "control_dispatch" => Dispatch,
            "critical_read_enter" => ReadEnter(rid),
            "critical_read_exit" => ReadExit(rid),
            "critical_write_enter" => WriteEnter(rid),
            "critical_write_exit" => WriteExit(rid),
            "actor_close" => Close,
            "actor_retire" => Retire,
            _ => return Err("unknown event kind".into()),
        };
        typed.push(Event {
            actor,
            generation,
            kind,
        });
    }
    model::validate(&typed).ok_or_else(|| "invalid observed lifecycle ordering".into())
}

fn contract() -> Result<(), String> {
    let v = parse(CONTRACT.as_bytes())?;
    if v["schema"] != "atto.actor-trace.v2"
        || v["version"] != 2
        || v["max_events"] != 100_000
        || v["max_actor_incarnations"] != 256
        || v["max_active_receivers_per_actor"] != 256
        || v["event_base_fields"] != serde_json::json!(BASE)
        || v["producer"]["required"] != serde_json::json!(["backend", "subject", "emission"])
        || v["producer"]["backends"] != serde_json::json!(BACKENDS)
        || v["producer"]["subjects"] != serde_json::json!(SUBJECTS)
        || v["producer"]["emissions"] != serde_json::json!(EMISSIONS)
        || !v["status"]
            .as_str()
            .is_some_and(|s| s.contains("NOT_A_RUNTIME_PROOF"))
    {
        return Err("contract vocabulary mismatch".into());
    }
    let events = v["events"].as_object().ok_or("missing event vocabulary")?;
    if events.len() != EVENTS.len()
        || EVENTS
            .iter()
            .any(|(name, fields)| events.get(*name) != Some(&serde_json::json!(fields)))
    {
        return Err("event vocabulary mismatch".into());
    }
    for key in [
        "send_accept",
        "control_admit",
        "receive_start",
        "critical_read_enter",
        "critical_write_enter",
        "actor_retire",
        "complete",
    ] {
        if !v["semantics"][key].as_str().is_some_and(|s| !s.is_empty()) {
            return Err("missing semantic obligation".into());
        }
    }
    Ok(())
}
fn run() -> Result<(), String> {
    contract()?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return Err("usage: atto-trace-v2-reference TRACE.json ... (reference only)".into());
    }
    for path in args {
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(|e| e.to_string())?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let c = verify(&parse(&bytes)?)?;
        println!(
            "ACTOR_TRACE_V2_PASS {} {}",
            std::path::Path::new(&path).display(),
            serde_json::json!({
                "spawns": c.spawns, "admitted": c.admitted, "completed": c.completed,
                "discarded": c.discarded, "control_dispatches": c.control,
                "parallel_receives_witnessed": c.parallel, "parallel_reads_witnessed": c.reads,
                "cross_actor_overlap_witnessed": c.cross
            })
        );
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("ACTOR_TRACE_V2_REJECTED: {e}");
        std::process::exit(1);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn valid() -> Value {
        json!({"schema":"atto.actor-trace.v2","complete":true,
            "producer":{"backend":"reference","subject":"reference_model","emission":"online_linearization_points"},
            "events":[
                {"seq":0,"kind":"actor_spawn","actor_id":"a","generation":1,"serial":true},
                {"seq":1,"kind":"send_accept","actor_id":"a","generation":1,"message_id":"m"},
                {"seq":2,"kind":"receive_start","actor_id":"a","generation":1,"message_id":"m","receiver_id":"r"},
                {"seq":3,"kind":"receive_complete","actor_id":"a","generation":1,"message_id":"m","receiver_id":"r"},
                {"seq":4,"kind":"actor_close","actor_id":"a","generation":1},
                {"seq":5,"kind":"actor_retire","actor_id":"a","generation":1}]})
    }
    #[test]
    fn contract_vocabulary_and_semantic_obligations() {
        contract().unwrap();
    }
    #[test]
    fn wire_positive_and_closed_shape() {
        let v = valid();
        let c = verify(&parse(v.to_string().as_bytes()).unwrap()).unwrap();
        assert_eq!(
            (c.spawns, c.admitted, c.completed, c.discarded),
            (1, 1, 1, 0)
        );
        for (i, field, bad) in [
            (0, "serial", json!(1)),
            (1, "message_id", json!("")),
            (2, "seq", json!(2.0)),
            (3, "generation", json!(9007199254740992u64)),
            (3, "generation", json!(true)),
            (4, "actor_id", json!("é")),
            (5, "generation", json!(0)),
            (5, "unexpected", Value::Null),
            (1, "receiver_id", Value::Null),
            (4, "kind", json!("other")),
        ] {
            let mut changed = v.clone();
            changed["events"][i][field] = bad;
            assert!(verify(&changed).is_err(), "event {i} field {field}");
        }
        let mut changed = v.clone();
        changed["events"][0]
            .as_object_mut()
            .unwrap()
            .remove("serial");
        assert!(verify(&changed).is_err());
    }
    #[test]
    fn malformed_duplicate_and_nonfinite_json_rejected() {
        for bytes in [
            b"{\"x\":1,\"x\":2}".as_slice(),
            b"{\"x\":{\"a\":1,\"a\":2}}",
            b"{\"a\":1,\"\\u0061\":2}",
            b"[NaN]",
            b"[1e999]",
            b"{}{}",
            b"\"\xff\"",
        ] {
            assert!(parse(bytes).is_err());
        }
        assert!(parse(&vec![b' '; MAX_BYTES + 1]).is_err());
    }
    #[test]
    fn producer_and_settlement_fail_closed() {
        let v = valid();
        for (field, bad) in [
            ("backend", "js"),
            ("backend", "java"),
            ("subject", "runtime_host"),
            ("emission", "unknown"),
        ] {
            let mut changed = v.clone();
            changed["producer"][field] = json!(bad);
            assert!(verify(&changed).is_err());
        }
        let mut changed = v.clone();
        changed["producer"] = json!({"backend":"java","subject":"compiled_atto_guest","emission":"reconstructed_after_quiescence"});
        assert!(verify(&changed).is_err());
        let mut changed = v.clone();
        changed["complete"] = json!(false);
        assert!(verify(&changed).is_err());
        let mut changed = v;
        changed["events"].as_array_mut().unwrap().pop();
        assert!(verify(&changed).is_err());
    }
    #[test]
    fn identity_space_exceeds_old_u8_reference_range() {
        let mut v = valid();
        let rows = v["events"].as_array_mut().unwrap();
        rows.clear();
        // One actor; many unique messages and receivers must not alias or wrap.
        rows.push(
            json!({"seq":0,"kind":"actor_spawn","actor_id":"a","generation":1,"serial":true}),
        );
        for i in 0..300 {
            for kind in ["send_accept", "receive_start", "receive_complete"] {
                let mut row = json!({"seq":rows.len(),"kind":kind,"actor_id":"a","generation":1,"message_id":format!("m{i}")});
                if kind != "send_accept" {
                    row["receiver_id"] = json!(format!("r{i}"));
                }
                rows.push(row);
            }
        }
        for kind in ["actor_close", "actor_retire"] {
            rows.push(json!({"seq":rows.len(),"kind":kind,"actor_id":"a","generation":1}));
        }
        assert_eq!(verify(&v).unwrap().completed, 300);
    }
}
