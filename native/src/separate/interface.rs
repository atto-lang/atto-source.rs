//! Experimental compiled-package envelope. This preserves the established
//! SC-01 pair pin. It does not read .attoi or assign semantics to new types.
use super::*;
use serde_json::json;

pub const LIMIT: usize = 512 * 1024;

pub fn encode(header: &str) -> Result<String, String> {
    let h = decode(header)?;
    if h.abi != V3 {
        return Err("v4 requires declared scalar module".into());
    }
    let mut semantics = std::collections::BTreeMap::new();
    let mut linkage = std::collections::BTreeMap::new();
    for (name, d) in declarations(&h, header)? {
        let arity = d.contract.parameters.len();
        // The profile fixes these facts for every admitted signature. No
        // inference from a missing declaration or a foreign ABI is allowed.
        semantics.insert(
            name.clone(),
            json!({
                "kind":"fnc","parameters":vec!["int";arity],"result":"int",
                "ownership":{"parameters":vec!["value";arity],"result":"value"},
                "lifetimes":[],"callbacks":[],"generics":[],
                "effects":{"execution":d.contract.execution,"blocking":d.contract.blocking,
                           "heap":d.contract.heap,"may_trap":d.contract.may_trap},
                "semantic_sha256":d.semantic_sha256
            }),
        );
        linkage.insert(
            name,
            json!({
                "symbol":d.symbol,"parameters":vec!["i64";arity],"result":"i64",
                "abi_sha256":d.abi_sha256
            }),
        );
    }
    let text = json!({
        "format":"atto-native-contract-v4",
        "profile":"sc01-declared-checked-i64",
        "native":h,
        "semantics":semantics,
        "linkage":{"convention":"target-default","cpu":"baseline","exports":linkage}
    })
    .to_string();
    if text.len() > LIMIT {
        return Err("compiled contract too large".into());
    }
    Ok(text)
}

/// Recover the original canonical SC-01 header, then compare every contract
/// byte with the one supported projection. The caller must still check the
/// recovered header and object against a pin from an independent authority.
pub fn recover(text: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Projection {
        native: Header,
    }
    if text.len() > LIMIT {
        return Err("compiled contract too large".into());
    }
    let projection: Projection = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let header = projection.native.canonical()?;
    if encode(&header)? != text {
        return Err("noncanonical or incompatible compiled contract".into());
    }
    Ok(header)
}
