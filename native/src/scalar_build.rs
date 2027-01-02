//! Opt-in native Linux build. Plan, compiler, linker and the *previous receipt
//! digest* come from the build owner. Prior directory contents are untrusted.
use super::{bounded_bytes, bounded_read, new_output, zed};
use oreslang_source_rs::separate::{
    self,
    build::{identity, requirements, Calls, Checked},
    PackageInput, MAX_OBJECT_BYTES, MAX_PACKAGES, TOTAL_OBJECT_BYTES,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

const FORMAT: &str = "atto-scalar-build-v1";
const LIMIT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u32,
    entry: String,
    #[serde(default)]
    library: Vec<Library>,
    #[serde(default)]
    binary: Vec<Binary>,
    zed: Option<Zed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binary {
    pin: String,
    contract: String,
    object: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    package: String,
    provider: Option<String>,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Zed {
    lock: String,
    mapping: String,
    home: String,
    signed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: String,
    compiler_sha256: String,
    program_sha256: String,
    units: BTreeMap<String, Row>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    action: String,
    source_sha256: Option<String>,
    input_sha256: Option<String>,
    object_sha256: String,
    pin: Option<String>,
    requires: Vec<String>,
    calls: Option<Calls>,
    declarations: Option<serde_json::Value>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    bounded_bytes(path.to_str().ok_or("non-UTF8 build path")?, limit)
}
fn compiler_hash() -> Result<String, String> {
    let mut exe = fs::File::open("/proc/self/exe").map_err(err)?;
    let mut digest = Sha256::new();
    std::io::copy(&mut exe, &mut digest).map_err(err)?;
    Ok(format!("{:x}", digest.finalize()))
}

struct Cache<'a> {
    dir: &'a Path,
    rows: BTreeMap<String, Row>,
}

impl<'a> Cache<'a> {
    fn load(previous: &'a [String], compiler: &str) -> Result<Option<Self>, String> {
        let (dir, digest) = match previous {
            [] => return Ok(None),
            [path, digest] => (Path::new(path), digest),
            _ => return Err("expected PREVIOUS_DIR TRUSTED_RECEIPT_SHA256".into()),
        };
        let bytes = read(&dir.join("receipt.json"), LIMIT)?;
        if &hash(&bytes) != digest {
            return Err("previous scalar receipt digest mismatch".into());
        }
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(err)?;
        if receipt.schema != FORMAT || receipt.units.len() > MAX_PACKAGES + 1 {
            return Err("incompatible scalar receipt".into());
        }
        Ok((receipt.compiler_sha256 == compiler).then_some(Self {
            dir,
            rows: receipt.units,
        }))
    }

    fn object(&self, id: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(row) = self
            .rows
            .get(id)
            .filter(|r| r.input_sha256.as_deref() == Some(key))
        else {
            return Ok(None);
        };
        let bytes = read(
            &self.dir.join(object_name(row.pin.as_deref())?),
            MAX_OBJECT_BYTES,
        )?;
        if bytes.is_empty() || hash(&bytes) != row.object_sha256 {
            return Err(format!("cached object mismatch for {id}"));
        }
        Ok(Some(bytes))
    }
}

fn object_name(pin: Option<&str>) -> Result<String, String> {
    match pin {
        None => Ok("app.o".into()),
        Some(p) if p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(format!("dep-{p}.o"))
        }
        _ => Err("invalid build object pin".into()),
    }
}

fn views(snapshots: &[zed::Snapshot]) -> Vec<PackageInput<'_>> {
    snapshots
        .iter()
        .map(|(pin, header, object)| PackageInput {
            pin,
            header,
            object,
        })
        .collect()
}

fn row(header: Option<&str>, object: &[u8], requires: Vec<String>) -> Result<Row, String> {
    let declarations = header
        .map(|h| serde_json::from_str(&separate::describe_header(h)?).map_err(err))
        .transpose()?;
    Ok(Row {
        action: "external".into(),
        source_sha256: None,
        input_sha256: None,
        object_sha256: hash(object),
        pin: header.map(|h| separate::artifact_pin(h, object)),
        requires,
        calls: None,
        declarations,
    })
}

fn generate(
    checked: Checked,
    src: &str,
    cache: Option<&Cache>,
    receipt: &mut Receipt,
) -> Result<Vec<u8>, String> {
    let id = checked
        .header()
        .map(identity)
        .transpose()?
        .unwrap_or_else(|| "app".into());
    let cached = cache
        .map(|c| c.object(&id, checked.input()))
        .transpose()?
        .flatten();
    let (bytes, action) = match cached {
        Some(bytes) => (bytes, "reused"),
        None => (checked.emit()?, "compiled"),
    };
    if bytes.is_empty() || bytes.len() > MAX_OBJECT_BYTES {
        return Err("scalar object exceeds budget".into());
    }
    let mut facts = row(checked.header(), &bytes, checked.requires().to_owned())?;
    facts.action = action.into();
    facts.calls = Some(checked.calls().clone());
    facts.input_sha256 = Some(checked.input().into());
    facts.source_sha256 = Some(hash(src.as_bytes()));
    if receipt.units.insert(id, facts).is_some() {
        return Err("duplicate scalar unit".into());
    }
    Ok(bytes)
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("scalar build driver currently requires Linux".into());
    }
    let [plan, out, previous @ ..] = args else {
        return Err("expected PLAN OUT [PREVIOUS_DIR TRUSTED_RECEIPT_SHA256]".into());
    };
    let plan: Plan = toml::from_str(&bounded_read(plan)?).map_err(err)?;
    if plan.version != 1 || plan.library.len() > MAX_PACKAGES {
        return Err("invalid scalar build plan".into());
    }
    let compiler = compiler_hash()?;
    let cache = Cache::load(previous, &compiler)?;
    let mut receipt = Receipt {
        schema: FORMAT.into(),
        compiler_sha256: compiler,
        program_sha256: String::new(),
        units: BTreeMap::new(),
    };
    let mut snapshots = match plan.zed {
        Some(z) => zed::load(
            if z.signed {
                "--use-zed-signed"
            } else {
                "--use-zed-lock"
            },
            &z.lock,
            &z.mapping,
            Some(&z.home),
        )?,
        None => vec![],
    };
    if snapshots.len() + plan.library.len() + plan.binary.len() > MAX_PACKAGES {
        return Err("too many scalar build modules".into());
    }
    let mut remaining = TOTAL_OBJECT_BYTES
        .checked_sub(snapshots.iter().map(|s| s.2.len()).sum())
        .ok_or("build closure too large")?;
    for binary in plan.binary {
        let text = String::from_utf8(bounded_bytes(&binary.contract, separate::interface::LIMIT)?)
            .map_err(err)?;
        let header = separate::interface::recover(&text)?;
        let bytes = bounded_bytes(&binary.object, remaining.min(MAX_OBJECT_BYTES))?;
        remaining -= bytes.len();
        snapshots.push((binary.pin, header, bytes));
    }
    for (pin, header, object) in &snapshots {
        let facts = row(Some(header), object, requirements(header)?)?;
        if facts.pin.as_ref() != Some(pin)
            || receipt.units.insert(identity(header)?, facts).is_some()
        {
            return Err("invalid or duplicate external module".into());
        }
    }
    // Inputs are listed dependency-first. Only earlier modules are visible.
    for library in plan.library {
        let src = bounded_read(&library.source)?;
        let unit = Checked::library(
            library.provider.as_deref().unwrap_or("zed"),
            &library.package,
            &src,
            &views(&snapshots),
        )?;
        let header = unit.header().ok_or("missing library header")?.to_owned();
        let bytes = generate(unit, &src, cache.as_ref(), &mut receipt)?;
        snapshots.push((separate::artifact_pin(&header, &bytes), header, bytes));
    }
    snapshots.sort_by(|a, b| a.0.cmp(&b.0));
    if snapshots.iter().map(|s| s.2.len()).sum::<usize>() > TOTAL_OBJECT_BYTES {
        return Err("build closure too large".into());
    }
    let src = bounded_read(&plan.entry)?;
    let unit = Checked::application(&src, &views(&snapshots))?;
    let app = generate(unit, &src, cache.as_ref(), &mut receipt)?;
    let out = Path::new(out);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(out).map_err(err)?;
    match publish(out, &mut receipt, &snapshots, &app) {
        Ok(digest) => {
            println!("{digest}");
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_dir_all(out);
            Err(e)
        }
    }
}

fn publish(
    dir: &Path,
    receipt: &mut Receipt,
    snapshots: &[zed::Snapshot],
    app: &[u8],
) -> Result<String, String> {
    let dir = fs::canonicalize(dir).map_err(err)?;
    let mut linker = Command::new("cc");
    let exe = dir.join("program");
    new_output(&dir.join("app.o"), app)?;
    linker.arg(dir.join("app.o"));
    for (pin, header, bytes) in snapshots {
        let path = dir.join(object_name(Some(pin))?);
        new_output(&path, bytes)?;
        let contract = separate::interface::encode(header)?;
        new_output(
            &dir.join(format!("{pin}.contract.json")),
            contract.as_bytes(),
        )?;
        linker.arg(path);
    }
    if !linker.arg("-o").arg(&exe).status().map_err(err)?.success() {
        return Err("scalar native link failed".into());
    }
    receipt.program_sha256 = hash(&read(&exe, 2 * TOTAL_OBJECT_BYTES)?);
    let bytes = serde_json::to_vec(receipt).map_err(err)?;
    if bytes.len() > LIMIT {
        return Err("scalar receipt exceeds budget".into());
    }
    // The receipt is the commit marker. Never update a previous generation.
    new_output(&dir.join("receipt.pending"), &bytes)?;
    fs::rename(dir.join("receipt.pending"), dir.join("receipt.json")).map_err(err)?;
    Ok(hash(&bytes))
}
