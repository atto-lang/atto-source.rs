//! Snapshot-local, partial checked-new inventory for the future escape producer.
//! Never a canonical allocation identity or proof of complete source coverage.
//! Earlier lowering can synthesize new expressions; struct/capture provenance,
//! retention edges, exceptional paths and summaries are not modeled.
use crate::{Diagnostic, Pos, index_export::{self, FnRecord}};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub id: String,
    pub function: String,
    pub arity: u32,
    pub ordinal: u32,
    pub class: String,
    pub line: u32,
    pub col: u32,
    pub boundary_mask: u8,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub unit: String,
    pub source_sha256: String,
    pub coverage: &'static str,
    pub placement_authorized: bool,
    pub gap: &'static str,
    pub sites: Vec<Site>,
}
fn denied(msg:&str)->Diagnostic {
    Diagnostic::new(Pos::default(), "E_ESCAPE_NEW_SEED", msg)
}
fn field(out:&mut Vec<u8>, s:&str){
    out.extend_from_slice(&(s.len() as u64).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}
fn report(records:&[FnRecord], source:&str, unit:&str)->Result<Report,Diagnostic>{
    if records.is_empty() || records.len()>4096 {
        return Err(denied("checked function inventory unavailable or over budget"));
    }
    let digest=crate::sha256::hex_digest(source.as_bytes());
    let mut sites=Vec::new();
    let mut functions=BTreeSet::new();
    let mut ids=BTreeSet::new();
    for f in records {
        if f.rejected.is_some() || f.ix.checked_new_overflow || f.qname.len()>1024
            || f.owner.len()>1024 {
            return Err(denied("rejected or over-budget checked function"));
        }
        if f.ix.checked_new_sites.is_empty(){continue;}
        if !functions.insert((&f.owner,&f.qname,f.arity)) {
            return Err(denied("ambiguous checked function identity"));
        }
        for (ordinal,s) in f.ix.checked_new_sites.iter().enumerate(){
            if sites.len()>=4096{return Err(denied("unit site budget"));}
            let ordinal=ordinal as u32;
            let mut key=b"atto-rs-checked-new-seed-v1\0".to_vec();
            for part in [unit,digest.as_str(),f.owner.as_str(),f.qname.as_str(),s.class.as_str()] {
                field(&mut key,part);
            }
            key.extend_from_slice(&f.arity.to_be_bytes());
            key.extend_from_slice(&ordinal.to_be_bytes());
            let id=crate::sha256::hex_digest(&key);
            if !ids.insert(id.clone()){return Err(denied("duplicate site ID"));}
            sites.push(Site{id,function:f.qname.clone(),arity:f.arity,ordinal,
                class:s.class.clone(),line:s.pos.line,col:s.pos.col,boundary_mask:32});
        }
    }
    Ok(Report{unit:unit.to_owned(),source_sha256:digest,coverage:"partial",
        placement_authorized:false,
        gap:"checked-new sites only; original allocation provenance and retention unavailable",
        sites})
}
struct Capture;
impl Drop for Capture {
    fn drop(&mut self){let _=index_export::finish();}
}
/// Opt-in diagnostic: unchanged ordinary guest and a partial inventory.
/// Unsupported specialized paths fail closed. Empty inventory is partial.
pub fn compile_with_checked_new_seed(source:&str,unit:&str)->Result<(Vec<u8>,Report),Diagnostic>{
    if source.len()>crate::SOURCE_CAP || source.starts_with('\u{feff}')
        || source.contains('\0') || unit.len()>1024 || !crate::valid_index_unit(unit)
        || index_export::enabled(){
        return Err(denied("invalid unit, source or nested capture"));
    }
    if crate::library::expand(source)?!=source {
        return Err(denied("library-expanded units require dependencies"));
    }
    index_export::begin();
    let _capture=Capture;
    let bytes=crate::compile(source)?;
    let records=index_export::finish();
    let report=report(&records,source,unit)?;
    Ok((bytes,report))
}
