//! Checked SC-01 build units. Only the final consumer admits the full closure.
//! Every build rechecks source, even if no machine code needs regenerating.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub type Calls = BTreeMap<String, BTreeSet<String>>;

pub fn identity(header: &str) -> Result<String, String> {
    let h = decode(header)?;
    if h.abi != V3 {
        return Err("scalar graph requires declared modules".into());
    }
    Ok(format!("{}:{}:{}", h.provider, h.package, h.module))
}

pub fn requirements(header: &str) -> Result<Vec<String>, String> {
    Ok(decode(header)?.requires)
}

pub struct Checked {
    module: mir::Module,
    boundary: Boundary,
    header: Option<String>,
    requires: Vec<String>,
    calls: Calls,
    input: String,
}

impl Checked {
    pub fn library(
        provider: &str,
        package: &str,
        src: &str,
        inputs: &[PackageInput<'_>],
    ) -> Result<Self, String> {
        let (h, module, imports) = check_library(provider, package, src, inputs, false)?;
        let text = h.canonical()?;
        identity(&text)?;
        let base = prefix(&h, &text);
        Self::prepare(src, module, imports, inputs, h.requires, Some((base, text)))
    }

    pub fn application(src: &str, inputs: &[PackageInput<'_>]) -> Result<Self, String> {
        if inputs.is_empty() {
            return Err("missing scalar graph inputs".into());
        }
        let (body, imports, requires) = resolve(inputs, src, None, true)?;
        let module = checked_client(&body, &imports)?;
        Self::prepare(src, module, imports, inputs, requires, None)
    }

    fn prepare(
        src: &str,
        module: mir::Module,
        imports: Imports,
        inputs: &[PackageInput<'_>],
        requires: Vec<String>,
        output: Option<(String, String)>,
    ) -> Result<Self, String> {
        // Resolve local aliases through their actual linkage symbols, never
        // by splitting source names or guessing which package exported a name.
        let mut origins = BTreeMap::new();
        for input in inputs
            .iter()
            .filter(|i| requires.iter().any(|pin| pin == i.pin))
        {
            let h = decode(input.header)?;
            let id = identity(input.header)?;
            for (member, d) in declarations(&h, input.header)? {
                if origins
                    .insert(
                        d.symbol,
                        (id.clone(), member, d.semantic_sha256, d.abi_sha256),
                    )
                    .is_some()
                {
                    return Err("ambiguous import symbol".into());
                }
            }
        }
        let used = called_imports(&module, &imports);
        let mut calls = Calls::new();
        let mut witnesses = Vec::new();
        let mut selected = Vec::new();
        for import in &imports {
            if !used.contains(import.0.as_str()) {
                continue;
            }
            let (id, member, semantic, abi) =
                origins.get(&import.2).ok_or("unresolved scalar symbol")?;
            calls.entry(id.clone()).or_default().insert(member.clone());
            witnesses.push((import, semantic, abi));
            selected.push(import.clone());
        }
        // No imported bodies, constants, or layouts are embedded in SC-01.
        // Pin changes alone refresh the closure and require a new link. The
        // compiler binary digest is checked separately by the build driver.
        let material = serde_json::to_vec(&(
            "atto-checked-scalar-object-v1",
            target()?,
            sha256_hex(src.as_bytes()),
            output.as_ref().map(|o| &o.0),
            witnesses,
        ))
        .map_err(|e| e.to_string())?;
        let (boundary, header) = match output {
            Some((base, text)) => (Boundary::Producer(base, selected), Some(text)),
            None => (Boundary::Consumer(selected), None),
        };
        Ok(Self {
            module,
            boundary,
            header,
            requires,
            calls,
            input: sha256_hex(&material),
        })
    }

    pub fn emit(&self) -> Result<Vec<u8>, String> {
        codegen::emit_separate(&self.module, &self.boundary)
    }
    pub fn input(&self) -> &str {
        &self.input
    }
    pub fn header(&self) -> Option<&str> {
        self.header.as_deref()
    }
    pub fn requires(&self) -> &[String] {
        &self.requires
    }
    pub fn calls(&self) -> &Calls {
        &self.calls
    }
}
