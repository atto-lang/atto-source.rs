//! Explicit consumer pins for non-registry imports. Never consult ambient
//! downloads, resolve a package by its leaf name, or initiate network I/O.
use super::{err, FrozenRegistry, SnapshotSource, R};
use crate::import_v2::Source;

/// Each mapping is made by the host from its trusted dependency configuration.
/// A mapping grants access only through the exact source domain and locator.
pub struct LocatedPackage {
    pub(super) source: Source,
    pub(super) package: FrozenRegistry,
}

impl LocatedPackage {
    /// The host supplies the expected HTTPS locator, package name and lock
    /// digest independently of the downloaded bytes. Redirects grant no aliases.
    pub fn verify_https(
        locator: &str,
        expected_name: &str,
        expected_lock: &str,
        manifest: &str,
        lock: &str,
        inputs: &[SnapshotSource<'_>],
    ) -> R<Self> {
        if !crate::import_v2::valid_web_locator(locator) {
            return Err(err("E_IMPORT_PATH", "invalid HTTPS package locator"));
        }
        let package = FrozenRegistry::verify(expected_name, manifest, lock, expected_lock, inputs)?;
        Ok(Self {
            source: Source::Web(locator.into()),
            package,
        })
    }

    /// Resolve a descendant package from an explicit project root. Open every
    /// component relative to a pinned directory. Never follow symbolic links.
    /// The lock is authenticated before any source path from it is opened.
    #[cfg(target_os = "linux")]
    pub fn load_root(
        project_root: &std::path::Path,
        relative: &str,
        expected_name: &str,
        expected_lock: &str,
    ) -> R<Self> {
        use crate::package_resolver::{registry_source_paths, MAX_MANIFEST};
        if !crate::import_v2::valid_package_root(relative) {
            return Err(err("E_IMPORT_PATH", "invalid relative package root"));
        }
        let root = crate::secure_fs::LockedRoot::open(project_root)?;
        let read = |suffix: &str, limit, code| {
            root.read(&format!("{}/{suffix}", &relative[2..]), limit, code)
        };
        let lock = read(".atto.pkg.lock", MAX_MANIFEST * 4, "E_LOCK")?;
        let paths = registry_source_paths(&lock, expected_lock)?;
        let manifest = read(".atto.pkg.toml", MAX_MANIFEST, "E_MANIFEST")?;
        let files: Vec<_> = paths
            .iter()
            .map(|path| read(path, crate::SOURCE_CAP, "E_IMPORT_PATH"))
            .collect::<R<_>>()?;
        let inputs: Vec<_> = paths
            .iter()
            .zip(&files)
            .map(|(path, source)| SnapshotSource { path, source })
            .collect();
        let package =
            FrozenRegistry::verify(expected_name, &manifest, &lock, expected_lock, &inputs)?;
        Ok(Self {
            source: Source::PackageRoot(relative.into()),
            package,
        })
    }
}
