//! Direct ordinary source declaration projection. No generated names, overload
//! resolver, module transformations or runtime occurrence claims.
use crate::{ast::{Program,Type},check::TProgram,error_path_census::denied,Diagnostic,Pos};
use std::collections::BTreeSet;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct DirectDecl{pub name:String,pub pos:Pos,pub ret:Type}
pub(crate) fn describe(p:&Program)->Result<Vec<DirectDecl>,Diagnostic>{
    if p.funcs.is_empty()||p.funcs.len()>64||!p.classes.is_empty()||!p.enums.is_empty()
        ||!p.actors.is_empty()||p.actor_interface.is_some(){
        return Err(denied("unsupported direct declaration profile"));
    }
    let mut names=BTreeSet::new();let mut positions=BTreeSet::new();
    p.funcs.iter().map(|f|{
        if !f.params.is_empty()||f.is_generator||f.is_suspending
            ||!matches!(f.ret,Type::Int|Type::Bool|Type::Void|Type::Float|Type::Str)
            ||f.name.is_empty()||!f.name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_')
            ||!names.insert(f.name.as_str())||!positions.insert((f.pos.line,f.pos.col)){
            return Err(denied("direct declaration must be unique and zero-argument"));
        }
        Ok(DirectDecl{name:f.name.clone(),pos:f.pos,ret:f.ret})
    }).collect()
}
/// The real checker registers each top-level declaration and fills funcs[i]
/// in input order. Reject any transformed declaration vector (including
/// inserted synthetic functions) before exposing an ordinal.
pub(crate) fn verify(expected:&[DirectDecl],lowered:&Program,checked:&TProgram)->Result<(),Diagnostic>{
    if describe(lowered)?.as_slice()!=expected||checked.funcs.len()!=expected.len()
        ||checked.task_main||!checked.tasks.is_empty()||!checked.generators.is_empty()||!checked.actors.is_empty()
        ||checked.funcs.iter().zip(expected).any(|(f,d)|f.name!=d.name||!f.params.is_empty()||f.ret!=d.ret){
        return Err(denied("direct checked declaration correspondence unavailable"));
    }
    Ok(())
}
