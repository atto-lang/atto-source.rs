//! Zed VersionAttestationV1 field order is part of the signature contract.
use super::{err, Package};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    process::{Command, Stdio},
};

#[derive(Serialize, Deserialize)]
struct Payload {
    org: String,
    name: String,
    version: String,
    sha256: String,
    size: usize,
    format: String,
    vcs_tag: String,
    vcs_commit: String,
    published_at: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Detached {
    key_id: String,
    algorithm: String,
    signature_multibase: String,
}
#[derive(Deserialize)]
struct Metadata {
    #[serde(flatten)]
    payload: Payload,
    signatures: Vec<Detached>,
    #[serde(default)]
    yanked: bool,
    #[serde(default)]
    mirrors: Vec<serde_json::Value>,
}

fn decode<const N: usize>(text: &str) -> Result<[u8; N], String> {
    if text.len() > 2 * N + 1 {
        return Err("oversized publisher material".into());
    }
    let mut bytes = [0; N];
    let n = bs58::decode(text.strip_prefix('z').ok_or("expected base58btc")?)
        .onto(&mut bytes[..])
        .map_err(err)?;
    if n != N {
        return Err("invalid publisher material length".into());
    }
    Ok(bytes)
}
pub(super) fn verify(p: &Package, trusted: &str, bytes: &[u8]) -> Result<(), String> {
    let id = p
        .signed_by
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or("missing Zed signer")?;
    if p.signing_key.as_deref() != Some(trusted) {
        return Err("untrusted Zed publisher".into());
    }
    let key = VerifyingKey::from_bytes(&decode(trusted)?).map_err(err)?;
    let metadata: Metadata = serde_json::from_slice(bytes).map_err(err)?;
    let v = metadata.payload;
    if metadata.yanked
        || !metadata.mirrors.is_empty()
        || v.published_at.is_empty()
        || v.org != p.org
        || v.name != p.name
        || v.version != p.version
        || v.sha256 != p.sha256
        || v.size != p.size
        || v.format != p.format
        || v.vcs_tag != p.vcs_tag
        || v.vcs_commit != p.vcs_commit
    {
        return Err("unusable or mismatched Zed version metadata".into());
    }
    let mut matching = metadata.signatures.iter().filter(|s| s.key_id == id);
    let sig = matching.next().ok_or("missing pinned Zed signature")?;
    if matching.next().is_some() || sig.algorithm != "ed25519" {
        return Err("invalid Zed signature selection".into());
    }
    let signature = Signature::from_bytes(&decode(&sig.signature_multibase)?);
    key.verify_strict(&serde_json::to_vec(&v).map_err(err)?, &signature)
        .map_err(|_| "Zed signature verification failed".into())
}

fn get(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    // Use the system TLS trust store and ignore per-user curl configuration.
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--globoff",
            "--proto",
            "=https",
            "--max-time",
            "30",
            "--write-out",
            "%{http_code}",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let mut data = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(limit as u64 + 4)
        .read_to_end(&mut data);
    if read.is_err() || data.len() > limit + 3 {
        let _ = child.kill();
    }
    let status = child.wait().map_err(err)?;
    read.map_err(err)?;
    if data.len() > limit + 3 || !status.success() || !data.ends_with(b"200") {
        return Err("Zed registry request failed or exceeded budget".into());
    }
    data.truncate(data.len() - 3);
    Ok(data)
}
pub(super) fn fetch(p: &Package, key: &str) -> Result<Vec<u8>, String> {
    fetch_with(p, key, get)
}
fn fetch_with(
    p: &Package,
    key: &str,
    mut read: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let root = p.source.trim_end_matches('/');
    let host = root
        .strip_prefix("https://")
        .ok_or("expected HTTPS Zed registry")?;
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        || matches!(p.version.as_str(), "" | "." | "..")
        || !p
            .version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("invalid registry origin or version".into());
    }
    let meta = read(
        &format!(
            "{root}/v1/packages/{}/{}/versions/{}",
            p.org, p.name, p.version
        ),
        super::super::MAX_SOURCE_BYTES,
    )?;
    verify(p, key, &meta)?;
    read(&format!("{root}/v1/artifacts/{}", p.sha256), p.size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use std::{fs, io::Write};

    fn encode(bytes: &[u8]) -> String {
        format!("z{}", bs58::encode(bytes).into_string())
    }

    #[test]
    fn signed_registry_and_offline_build() -> Result<(), String> {
        use oreslang_source_rs::{separate, static_facts::sha256_hex};
        let (header, object) = separate::library(
            "zed",
            "@acme.app.math",
            "define module math { pub fnc answer(): int { return 42; } }",
        )?;
        let pin = separate::artifact_pin(&header, &object);
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (suffix, data) in [("atto.h", header.as_bytes()), ("o", &object[..])] {
            archive
                .start_file(
                    format!("{pin}.{suffix}"),
                    zip::write::SimpleFileOptions::default(),
                )
                .map_err(err)?;
            archive.write_all(data).map_err(err)?;
        }
        let archive = archive.finish().map_err(err)?.into_inner();
        let hash = sha256_hex(&archive);
        let size = archive.len();
        let signer = SigningKey::from_bytes(&[17; 32]);
        let key = encode(signer.verifying_key().as_bytes());
        let root = "https://registry.example";
        let fields = format!("org='acme'\nname='math'\nversion='1.0.0'\nsource='{root}'\n");
        let record=format!("{fields}size={size}\nformat='zip'\nvcs_tag='v1'\nvcs_commit='abcdef12'\nsha256='{hash}'\nsigned_by='test'\nsigning_key='{key}'\n");
        let p: Package = toml::from_str(&record).map_err(err)?;
        // Construct the upstream wire bytes independently of the reader.
        let payload = format!(
            r#"{{"org":"acme","name":"math","version":"1.0.0","sha256":"{hash}","size":{size},"format":"zip","vcs_tag":"v1","vcs_commit":"abcdef12","published_at":"2026-01-01T00:00:00Z"}}"#
        );
        let mut metadata: serde_json::Value = serde_json::from_str(&payload).map_err(err)?;
        metadata["download_url"] = json!("https://unexpected.example/file");
        metadata["signatures"] = json!([{"algorithm":"ed25519","key_id":"test","signature_multibase":encode(&signer.sign(payload.as_bytes()).to_bytes())}]);
        let good = metadata.to_string().into_bytes();
        let mut calls = Vec::new();
        let bytes = fetch_with(&p, &key, |url, limit| {
            calls.push(url.to_string());
            if calls.len() == 1 {
                Ok(good.clone())
            } else {
                assert_eq!(limit, size);
                Ok(archive.clone())
            }
        })?;
        assert_eq!(
            calls,
            [
                format!("{root}/v1/packages/acme/math/versions/1.0.0"),
                format!("{root}/v1/artifacts/{hash}")
            ]
        );
        assert_eq!(bytes, archive);
        assert!(verify(&p, "zwrong", &good).is_err());
        for (field, value) in [
            ("published_at", json!("changed")),
            ("yanked", json!(true)),
            ("signatures", json!([])),
            ("sha256", json!("changed")),
            ("version", json!("2.0.0")),
        ] {
            let mut bad = metadata.clone();
            bad[field] = value;
            let mut count = 0;
            assert!(fetch_with(&p, &key, |_, _| {
                count += 1;
                Ok(bad.to_string().into_bytes())
            })
            .is_err());
            assert_eq!(count, 1);
        }
        let home = std::env::temp_dir().join(format!("atto-zed-signed-{}", std::process::id()));
        fs::create_dir(&home).map_err(err)?;
        fs::create_dir(home.join("cache")).map_err(err)?;
        fs::write(home.join(format!("cache/{hash}.tar.gz")), bytes).map_err(err)?;
        let meta = home.join(format!("cache/{hash}.version.json"));
        fs::write(&meta, good).map_err(err)?;
        fs::write(
            home.join("lock"),
            format!("version=1\n[[package]]\n{record}"),
        )
        .map_err(err)?;
        fs::write(
            home.join("map"),
            format!("[[binding]]\n{fields}package='@acme.app.math'\npublisher_key='{key}'"),
        )
        .map_err(err)?;
        fs::write(home.join("app"),"import module math from pkg @acme.app.math; pub fnc main(): int { return math.answer(); }").map_err(err)?;
        let mut args =
            ["app", "out", "lock", "map", ""].map(|n| home.join(n).display().to_string());
        super::super::compile("--use-zed-signed", &args)?;
        assert!(home.join("out/app.o").is_file());
        args[1] = home.join("rejected").display().to_string();
        fs::remove_file(meta).map_err(err)?;
        assert!(super::super::compile("--use-zed-lock", &args).is_err());
        assert!(!home.join("rejected").exists());
        fs::remove_dir_all(home).map_err(err)?;
        Ok(())
    }
}
