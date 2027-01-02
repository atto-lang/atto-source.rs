//! Frozen Zed-Pkg v1 archive adapter. Both lock and mapping are trusted inputs.
mod signed;
use super::{bounded_bytes, bounded_read, publish_packages};
use oreslang_source_rs::{
    separate::{self, PackageInput, MAX_OBJECT_BYTES, MAX_PACKAGES, TOTAL_OBJECT_BYTES},
    static_facts::sha256_hex,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    version: u32,
    package: Vec<Package>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    org: String,
    name: String,
    version: String,
    source: String,
    sha256: String,
    size: usize,
    format: String,
    vcs_tag: String,
    vcs_commit: String,
    signed_by: Option<String>,
    signing_key: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Map {
    binding: Vec<Binding>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    org: String,
    name: String,
    version: String,
    source: String,
    package: String,
    publisher_key: Option<String>,
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn slug(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
struct Files(BTreeMap<String, Vec<u8>>);
impl Files {
    fn add(&mut self, name: &[u8], size: u64, reader: impl Read) -> Result<(), String> {
        let name = std::str::from_utf8(name).map_err(err)?;
        let (pin, suffix) = name.split_once('.').ok_or("invalid module archive name")?;
        let limit = match suffix {
            "atto.h" => 32768,
            "o" => MAX_OBJECT_BYTES,
            _ => return Err("unexpected module archive member".into()),
        };
        if !digest(pin)
            || size == 0
            || size > limit as u64
            || self.0.len() >= 2 * MAX_PACKAGES
            || self.0.contains_key(name)
        {
            return Err("invalid or duplicate archive member".into());
        }
        let mut data = Vec::new();
        reader.take(size + 1).read_to_end(&mut data).map_err(err)?;
        if data.len() as u64 != size {
            return Err("archive member size mismatch".into());
        }
        self.0.insert(name.into(), data);
        Ok(())
    }
    fn read(bytes: &[u8], format: &str, budget: &mut usize) -> Result<Self, String> {
        let mut files = Self::default();
        match format {
            "tar.gz" => {
                let decoder = flate2::bufread::GzDecoder::new(bytes);
                let mut raw = Vec::new();
                let mut limited = decoder.take(*budget as u64 + 1);
                limited.read_to_end(&mut raw).map_err(err)?;
                if raw.len() > *budget || !limited.into_inner().into_inner().is_empty() {
                    return Err("archive exceeds budget or has trailing data".into());
                }
                *budget -= raw.len();
                let mut archive = tar::Archive::new(raw.as_slice());
                for entry in archive.entries().map_err(err)?.raw(true) {
                    let entry = entry.map_err(err)?;
                    if !entry.header().entry_type().is_file() {
                        return Err("expected regular tar member".into());
                    }
                    let name = entry.path_bytes().into_owned();
                    files.add(&name, entry.size(), entry)?;
                }
                if archive.into_inner().iter().any(|b| *b != 0) {
                    return Err("trailing tar data".into());
                }
            }
            "zip" => {
                let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
                if archive.len() > 2 * MAX_PACKAGES {
                    return Err("too many ZIP members".into());
                }
                for i in 0..archive.len() {
                    let entry = archive.by_index(i).map_err(err)?;
                    if !entry.is_file() || entry.is_symlink() {
                        return Err("expected regular ZIP member".into());
                    }
                    *budget = budget
                        .checked_sub(usize::try_from(entry.size()).map_err(err)?)
                        .ok_or("ZIP exceeds budget")?;
                    let name = entry.name_raw().to_owned();
                    files.add(&name, entry.size(), entry)?;
                }
            }
            _ => return Err("unsupported Zed archive format".into()),
        }
        if files.0.is_empty() {
            return Err("empty module archive".into());
        }
        Ok(files)
    }
}

pub(super) fn compile(mode: &str, args: &[String]) -> Result<(), String> {
    let (source, out, lock, map, home) = match (mode, args) {
        ("--use-zed-registry", [source, out, lock, map]) => (source, out, lock, map, None),
        ("--use-zed-lock" | "--use-zed-signed", [source, out, lock, map, home]) => {
            (source, out, lock, map, Some(home))
        }
        _ => return Err("expected SOURCE OUT LOCK MAP and ZED_HOME for offline builds".into()),
    };
    let snapshots = load(mode, lock, map, home)?;
    let inputs: Vec<_> = snapshots
        .iter()
        .map(|(pin, header, object)| PackageInput {
            pin,
            header,
            object,
        })
        .collect();
    publish_packages(source, out, &inputs)
}

pub(super) type Snapshot = (String, String, Vec<u8>);

pub(super) fn load(
    mode: &str,
    lock: &str,
    map: &str,
    home: Option<&String>,
) -> Result<Vec<Snapshot>, String> {
    let lock: Lock = toml::from_str(&bounded_read(lock)?).map_err(err)?;
    let map: Map = toml::from_str(&bounded_read(map)?).map_err(err)?;
    if lock.version != 1
        || lock.package.is_empty()
        || lock.package.len() > MAX_PACKAGES
        || map.binding.len() != lock.package.len()
    {
        return Err("invalid Zed lock or binding count".into());
    }
    let mut names = BTreeSet::new();
    let mut bindings = BTreeMap::new();
    for b in map.binding {
        if !names.insert(b.package.clone())
            || bindings
                .insert(
                    (b.org, b.name),
                    (b.version, b.source, b.package, b.publisher_key),
                )
                .is_some()
        {
            return Err("duplicate Zed binding".into());
        }
    }
    let mut compressed = TOTAL_OBJECT_BYTES + 1024 * 1024;
    let mut expanded = compressed;
    let mut snapshots = Vec::new();
    for p in lock.package {
        if !slug(&p.org)
            || !slug(&p.name)
            || !digest(&p.sha256)
            || p.size == 0
            || p.size > compressed
            || p.version.is_empty()
            || p.vcs_tag.is_empty()
            || p.vcs_commit.len() < 7
            || p.vcs_commit.len() > 128
            || !p
                .vcs_commit
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+:/-".contains(&b))
        {
            return Err("invalid locked Zed package".into());
        }
        let (version, registry, package, key) = bindings
            .remove(&(p.org.clone(), p.name.clone()))
            .ok_or("unmapped Zed package")?;
        if p.version != version || registry.is_empty() || p.source != registry {
            return Err("Zed version or registry mismatch".into());
        }
        let bytes = if let Some(home) = home {
            let cache = Path::new(home).join("cache");
            if mode == "--use-zed-signed"
                || key.is_some()
                || p.signed_by.is_some()
                || p.signing_key.is_some()
            {
                let trusted = key.as_deref().ok_or("missing trusted Zed publisher")?;
                let metadata = cache.join(format!("{}.version.json", p.sha256));
                signed::verify(
                    &p,
                    trusted,
                    &bounded_bytes(
                        metadata.to_str().ok_or("invalid metadata path")?,
                        super::MAX_SOURCE_BYTES,
                    )?,
                )?;
            }
            let path = cache.join(format!("{}.tar.gz", p.sha256));
            bounded_bytes(path.to_str().ok_or("invalid cache path")?, p.size)?
        } else {
            signed::fetch(&p, key.as_deref().ok_or("missing trusted Zed publisher")?)?
        };
        if bytes.len() != p.size || sha256_hex(&bytes) != p.sha256 {
            return Err("Zed archive integrity mismatch".into());
        }
        compressed -= p.size;
        let mut files = Files::read(&bytes, &p.format, &mut expanded)?.0;
        while let Some((name, header)) = files.pop_first() {
            let pin = name
                .strip_suffix(".atto.h")
                .ok_or("missing module header")?;
            let object = files
                .remove(&format!("{pin}.o"))
                .ok_or("missing module object")?;
            let header = String::from_utf8(header).map_err(err)?;
            separate::check_zed_module(&header, &package)?;
            if snapshots.len() >= MAX_PACKAGES {
                return Err("too many modules".into());
            }
            snapshots.push((pin.to_owned(), header, object));
        }
    }
    Ok(snapshots)
}
