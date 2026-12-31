//! Descriptor generation for `std.ai.schema` from Atto programs.
//!
//! A `define class` whose fields are all scalar (`int` / `bool`) is a
//! typed AI result shape. This module turns such a class into a
//! [`TypedAiDescriptor`] — the compiler-side counterpart of the shared
//! schema IR in `atto-common-source/tools/typed-ai-schema-ir`.
//!
//! The canonical encoding and digest here are byte-for-byte the IR
//! crate's: same IR id, same field encoding (`len:name=discriminant`),
//! same limits line, same FNV-1a 64. A descriptor generated here must
//! therefore carry the same digest as the IR crate's descriptor for the
//! same fields and limits. The `string` kind is deliberately absent:
//! the parser accepts string fields, but this module has no descriptor
//! kind for them. Generation fails closed with a diagnostic instead of
//! inventing a mapping.
//!
//! Generation runs on the parsed [`Program`], before checking, so it
//! describes only `Type::Int` / `Type::Bool` fields; every other type
//! (string, named, class, enum, actor reference, void) is rejected.

use crate::ast::{ClassDecl, Program, Type};
use crate::diag::{Diagnostic, Pos};

/// IR identifier, shared with `atto-typed-ai-schema-ir`.
pub const IR_ID: &str = "atto-typed-ai-schema-ir/v1";
/// Only IR version defined so far.
pub const SCHEMA_IR_VERSION: u32 = 1;

/// Scalar kinds this compiler can describe. Discriminants match the
/// shared IR: integer = 0, boolean = 1 (string = 2, unsupported here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiKind {
    Integer,
    Boolean,
}

impl AiKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AiKind::Integer => "integer",
            AiKind::Boolean => "boolean",
        }
    }

    pub fn discriminant(&self) -> u8 {
        match self {
            AiKind::Integer => 0,
            AiKind::Boolean => 1,
        }
    }
}

/// One descriptor field, in declaration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiField {
    pub name: String,
    pub kind: AiKind,
}

/// Reference (trial host) ceilings, shared with the spec, JS host,
/// Forge decoder and the schema IR crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiLimits {
    pub max_fields: usize,
    pub max_name: usize,
    pub max_string: usize,
    pub max_input: usize,
    pub max_prompt: usize,
    pub max_chunks: usize,
    pub max_attempts: usize,
    pub max_deadline_ms: u64,
}

impl Default for AiLimits {
    fn default() -> Self {
        AiLimits {
            max_fields: 32,
            max_name: 64,
            max_string: 1024,
            max_input: 16_384,
            max_prompt: 8_192,
            max_chunks: 128,
            max_attempts: 8,
            max_deadline_ms: 60_000,
        }
    }
}

/// A generated descriptor. The class name is provenance only: it is
/// not part of the canonical encoding, digest or JSON, so two classes
/// with the same fields and limits share a digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedAiDescriptor {
    pub class_name: String,
    pub fields: Vec<AiField>,
    pub limits: AiLimits,
    pub digest_hex: String,
}

impl TypedAiDescriptor {
    /// Canonical text encoding fed to the digest. Identical to
    /// `Schema::canonical_bytes` in the schema IR crate.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(IR_ID.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(format!("version={SCHEMA_IR_VERSION}\n").as_bytes());
        for field in &self.fields {
            out.extend_from_slice(format!("{}:{}={}\n", field.name.len(), field.name, field.kind.discriminant()).as_bytes());
        }
        let l = &self.limits;
        out.extend_from_slice(
            format!(
                "limits={},{},{},{},{},{},{},{}\n",
                l.max_fields, l.max_name, l.max_string, l.max_input, l.max_prompt, l.max_chunks, l.max_attempts, l.max_deadline_ms
            )
            .as_bytes(),
        );
        out
    }

    /// Deterministic canonical JSON, same shape as the IR crate's
    /// `Descriptor::to_canonical_json`.
    pub fn to_canonical_json(&self) -> String {
        let l = &self.limits;
        let mut out = String::new();
        out.push_str("{\"ir\":\"atto-typed-ai-schema-ir/v1\",\"version\":1,\"digest\":");
        out.push_str(&format!("\"{}\"", self.digest_hex));
        out.push_str(",\"limits\":{\"max_fields\":");
        out.push_str(&l.max_fields.to_string());
        out.push_str(",\"max_name\":");
        out.push_str(&l.max_name.to_string());
        out.push_str(",\"max_string\":");
        out.push_str(&l.max_string.to_string());
        out.push_str(",\"max_input\":");
        out.push_str(&l.max_input.to_string());
        out.push_str(",\"max_prompt\":");
        out.push_str(&l.max_prompt.to_string());
        out.push_str(",\"max_chunks\":");
        out.push_str(&l.max_chunks.to_string());
        out.push_str(",\"max_attempts\":");
        out.push_str(&l.max_attempts.to_string());
        out.push_str(",\"max_deadline_ms\":");
        out.push_str(&l.max_deadline_ms.to_string());
        out.push_str("},\"fields\":[");
        for (i, field) in self.fields.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!("{{\"name\":\"{}\",\"kind\":\"{}\"}}", field.name, field.kind.as_str()));
        }
        out.push_str("]}");
        out
    }
}

fn digest_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(16);
    for b in hash.to_be_bytes() {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn valid_name(name: &str, max_name: usize) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= max_name
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

fn err(pos: Pos, code: &'static str, message: String) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

/// Generate a descriptor for the named `define class` in a parsed
/// program. Fails closed: unknown class, empty class, too many
/// fields, bad or duplicate field names, and any non-scalar field
/// type are all diagnostics, never a partial descriptor.
pub fn descriptor_for_class(program: &Program, class_name: &str) -> Result<TypedAiDescriptor, Diagnostic> {
    let decl = program.classes.iter().find(|c| c.name == class_name).ok_or_else(|| {
        err(
            Pos { line: 1, col: 1 },
            "E_TYPED_AI_UNKNOWN_CLASS",
            format!("no class named '{class_name}' in this program"),
        )
    })?;
    descriptor_for_decl(decl)
}

/// Generate a descriptor directly from a class declaration.
pub fn descriptor_for_decl(decl: &ClassDecl) -> Result<TypedAiDescriptor, Diagnostic> {
    let limits = AiLimits::default();
    if decl.fields.is_empty() {
        return Err(err(
            decl.pos,
            "E_TYPED_AI_EMPTY",
            format!("class '{}' has no fields to describe", decl.name),
        ));
    }
    if decl.fields.len() > limits.max_fields {
        return Err(err(
            decl.pos,
            "E_TYPED_AI_TOO_MANY_FIELDS",
            format!(
                "class '{}' has {} fields, over the {}-field limit",
                decl.name,
                decl.fields.len(),
                limits.max_fields
            ),
        ));
    }
    let mut fields = Vec::with_capacity(decl.fields.len());
    for field in &decl.fields {
        if !valid_name(&field.name, limits.max_name) {
            return Err(err(
                field.pos,
                "E_TYPED_AI_BAD_NAME",
                format!(
                    "field '{}' is not a lowercase snake_case name of at most {} bytes",
                    field.name, limits.max_name
                ),
            ));
        }
        if fields.iter().any(|f: &AiField| f.name == field.name) {
            return Err(err(
                field.pos,
                "E_TYPED_AI_DUPLICATE_NAME",
                format!("duplicate field name '{}'", field.name),
            ));
        }
        let kind = match field.ty {
            Type::Int => AiKind::Integer,
            Type::Bool => AiKind::Boolean,
            _ => {
                return Err(err(
                    field.pos,
                    "E_TYPED_AI_UNSUPPORTED_TYPE",
                    format!(
                        "field '{}' has a non-scalar type; only int and bool can be described",
                        field.name
                    ),
                ));
            }
        };
        fields.push(AiField {
            name: field.name.clone(),
            kind,
        });
    }
    let mut descriptor = TypedAiDescriptor {
        class_name: decl.name.clone(),
        fields,
        limits,
        digest_hex: String::new(),
    };
    descriptor.digest_hex = digest_hex(&descriptor.canonical_bytes());
    Ok(descriptor)
}
