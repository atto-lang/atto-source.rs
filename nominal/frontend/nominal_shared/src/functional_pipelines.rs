//! Linked source graph identities from the original shared frontend.

pub(crate) fn reserved_sum_name(word: &str) -> bool {
    matches!(word, "Option" | "Result" | "Some" | "None" | "Ok" | "Err")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LinkedImportKind {
    // Shared by the CLI and Linux host object linker. The host session
    // currently constructs only module imports; direct function imports
    // remain part of the CLI's verified linked-source contract.
    #[allow(dead_code)]
    Function,
    Module,
    /// The public declarations of a file that declares no module.
    Namespace,
    /// One type of a file, with the keyword that declares it.
    #[allow(dead_code)] // Constructed by the CLI, like `Function`.
    Type(&'static str),
}

pub struct LinkedUnit {
    pub kind: LinkedImportKind,
    pub exported_name: String,
    pub local_name: String,
    pub expected_namespace: Option<String>,
    pub compiler_owned: bool,
    pub source: String,
    pub imports: Vec<LinkedUnit>,
    // Absolute no-follow-admitted path; host-created synthetic units have no source identity.
    #[allow(dead_code)] // Used by the CLI nominal graph; synthetic host units have no identity.
    pub source_identity: Option<std::path::PathBuf>,
    /// The namespaces of this file and of the file that imports it, each with
    /// its package. `None` is a file that shares its names with no other.
    #[allow(dead_code)] // Used by the CLI nominal graph, like the path.
    pub scope: Option<String>,
    #[allow(dead_code)]
    pub importer_scope: Option<String>,
    /// The packages of this file and of the file that imports it.
    #[allow(dead_code)]
    pub package: Option<String>,
    #[allow(dead_code)]
    pub importer_package: Option<String>,
}
