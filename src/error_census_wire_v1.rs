//! Opt-in checked census wire reference for the existing compiler capture.
//! Context fields are caller-supplied index pins, not compiler-issued provenance.
//! The source and guest digests and checked function ordinal come from the capture.
//! No mapping to source declaration IDs, runtime occurrences or nominal matches.
use crate::{compile_with_error_path_census, error_path_census::{denied, Census, Kind, LexicalRoute, OperandOrigin}, Diagnostic};
use std::fmt::Write;

pub struct IndexContext<'a> {
    pub compiler_sha: &'a str,
    pub graph_sha256: &'a str,
    pub generation: u64,
    pub unit: &'a str,
    pub profile: &'a str,
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_context(c: &IndexContext<'_>) -> bool {
    hex(c.compiler_sha, 40) && hex(c.graph_sha256, 64)
        && c.generation <= i64::MAX as u64
        && !c.unit.is_empty() && c.unit.len() <= 512
        && c.unit.split('/').all(|p| !p.is_empty() && p != "." && p != ".."
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)))
        && matches!(c.profile, "STRICT" | "COMPATIBILITY")
}
fn kind(k: Kind) -> &'static str {
    match k { Kind::Step => "STEP", Kind::Throw => "THROW", Kind::Raise => "RAISE",
        Kind::Return => "RETURN", Kind::Propagate => "PROPAGATE", Kind::Gap => "GAP" }
}
fn number(n: Option<usize>) -> String {
    n.map(|x| x.to_string()).unwrap_or_else(|| "null".into())
}
/// Encodes only the trusted compiler capture, without accepting arbitrary
/// user-constructed Census objects. All quoted fields are validated ASCII.
fn encode(c: &Census, ctx: &IndexContext<'_>) -> Result<String, Diagnostic> {
    if !hex(&c.source_sha256, 64) || !hex(&c.guest_sha256, 64) {
        return Err(denied("invalid capture digest"));
    }
    let mut out = String::new();
    write!(&mut out, "{{\"pin\":{{\"producer\":\"RUST_CHECKED_CENSUS_V1\",\"compiler\":\"{}\",\"source\":\"{}\",\"guest\":\"{}\",\"graph\":\"{}\",\"generation\":\"{}\",\"unit\":\"{}\",\"profile\":\"{}\",\"function_index\":{}}},\"nodes\":[",
        ctx.compiler_sha,c.source_sha256,c.guest_sha256,ctx.graph_sha256,ctx.generation,ctx.unit,ctx.profile,c.function_index).unwrap();
    for (i,n) in c.nodes.iter().enumerate() {
        if i != 0 { out.push(','); }
        write!(&mut out, "{{\"kind\":\"{}\",\"targets\":[",kind(n.kind)).unwrap();
        for (j,t) in n.targets.iter().enumerate() {
            if j != 0 { out.push(','); }
            write!(&mut out,"{}",t).unwrap();
        }
        out.push_str("]}");
    }
    out.push_str("],\"catches\":[");
    for (i,h) in c.lexical_handlers.catches.iter().enumerate() {
        if i != 0 { out.push(','); }
        write!(&mut out,"{{\"ordinal\":{},\"saved_slot\":{},\"snapshot_slot\":{},\"outer_catch\":{}}}",
            h.ordinal,h.saved_slot,h.snapshot_slot,number(h.outer_catch)).unwrap();
    }
    out.push_str("],\"events\":[");
    for (i,e) in c.lexical_handlers.events.iter().enumerate() {
        if i != 0 { out.push(','); }
        let candidate = match e.route { LexicalRoute::CatchCandidate(n) => Some(n),
            LexicalRoute::OutsideLocalCatch => None };
        let (operand,slot) = match e.operand {
            OperandOrigin::FreshBuiltinError => ("FRESH_BUILTIN_ERROR",None),
            OperandOrigin::CaughtBuiltinError{handle_slot} => ("CAUGHT_BUILTIN_ERROR",Some(handle_slot as usize)),
            OperandOrigin::LocalBuiltinError{handle_slot} => ("LOCAL_BUILTIN_ERROR",Some(handle_slot as usize)),
        };
        write!(&mut out,"{{\"ordinal\":{},\"kind\":\"{}\",\"catch_candidate\":{},\"operand\":\"{}\",\"handle_slot\":{}}}",
            e.ordinal,kind(e.kind),number(candidate),operand,number(slot)).unwrap();
    }
    write!(&mut out,"],\"opaque_regions\":{}}}",c.lexical_handlers.opaque_regions).unwrap();
    if out.len() > 1024*1024 { return Err(denied("census wire budget")); }
    Ok(out)
}

/// Returns guest bytes unchanged plus diagnostic-only JSON. A consumer must
/// compare the entire pin against independent context; profile and graph
/// strings do not prove checked source-to-index correspondence.
pub fn compile_with_checked_census_wire(source: &str, ctx: &IndexContext<'_>) -> Result<(Vec<u8>,String), Diagnostic> {
    if !valid_context(ctx) { return Err(denied("invalid index context")); }
    let (guest,census) = compile_with_error_path_census(source)?;
    let wire = encode(&census,ctx)?;
    Ok((guest,wire))
}

/// Select distinct checked IR ordinals from one capture; no partial wire
/// batch is returned if one projection fails. These are diagnostic facts,
/// not a source mapping or a proof of actual runtime dispatch.
pub fn compile_with_checked_census_wires(source:&str,ctx:&IndexContext<'_>,selected:&[u32])
    ->Result<(Vec<u8>,Vec<String>),Diagnostic>{
    if !valid_context(ctx){return Err(denied("invalid index context"));}
    let (guest,censuses)=crate::compile_with_error_path_censuses(source,selected)?;
    let wires=censuses.iter().map(|c|encode(c,ctx)).collect::<Result<Vec<_>,_>>()?;
    Ok((guest,wires))
}

/// A declaration identity candidate, bound to the accompanying v1 wire and
/// caller-supplied package instance. It is not a resolver-issued attestation.
#[derive(Debug,PartialEq,Eq)]
pub struct DirectCensusIdentity{
    pub function_index:u32,
    pub declaration_line:u32,
    pub declaration_column:u32,
    pub canonical_declaration:Vec<u8>,
    pub wire:String,
}
/// Narrow profile: ordinary unchanged tokens, unique zero-argument top-level
/// declarations, no generated functions. Package instance is independently
/// supplied by the caller; no package authority or source edit span is proved.
pub fn compile_with_direct_census_identities(source:&str,ctx:&IndexContext<'_>,package_instance:&str,selected:&[u32])
    ->Result<(Vec<u8>,Vec<DirectCensusIdentity>),Diagnostic>{
    if !valid_context(ctx)||!ctx.unit.ends_with(".atto"){return Err(denied("invalid direct index context"));}
    crate::error_path_census::validate_selection(selected)?;
    let (guest,program,declarations)=crate::capture_direct_error_census(source)?;
    let censuses=crate::error_path_census::from_checked_selected(&program,source,&guest,selected)?;
    let mut seen=std::collections::BTreeSet::new();
    let rows=censuses.iter().map(|c|{
        let d=declarations.get(c.function_index as usize).ok_or_else(||denied("missing direct declaration"))?;
        let canonical=crate::incremental_declaration_id::DeclId{
            package_instance,scope_kind:"file",scope:ctx.unit,enclosing:&[],kind:"function",name:&d.name,overload:&[]
        }.canonical().map_err(denied)?;
        if !seen.insert(canonical.clone()){return Err(denied("duplicate canonical declaration"));}
        Ok(DirectCensusIdentity{function_index:c.function_index,declaration_line:d.pos.line,
            declaration_column:d.pos.col,canonical_declaration:canonical,wire:encode(c,ctx)?})
    }).collect::<Result<Vec<_>,Diagnostic>>()?;
    Ok((guest,rows))
}
