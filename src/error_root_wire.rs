//! Narrow source-declaration bridge to the partial AttoIndex wire.
use crate::{ast::{Stmt,Type},check::TProgram,error_path_census::{self,Kind},
    lexer::{self,Tok},parser::Parser,sha256::hex_digest,Diagnostic};
use std::fmt::Write;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Bundle {
    pub source_sha256:String,
    pub guest_sha256:String,
    pub sites:String,
    pub calls:String,
    pub paths:String,
    pub obligations:String,
}
type R<T>=Result<T,Diagnostic>;
fn denied(msg:&str)->Diagnostic{error_path_census::denied(msg)}

/// Check the original lexical envelope, not a transformed program. Only a
/// single ordinary main declaration, with one explicit terminal statement,
/// may map to source (module=0, declaration=0). No other top-level tokens.
pub(crate) fn source_root(source:&str)->R<Option<Kind>>{
    if source.len()>crate::SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){
        return Err(denied("invalid source"));
    }
    let tokens=lexer::lex(source)?;
    let word=|i:usize,s:&str|matches!(tokens.get(i).map(|t|&t.tok),Some(Tok::Ident(n)) if n==s);
    let tok=|i:usize,t:Tok|tokens.get(i).is_some_and(|v|v.tok==t);
    if !word(0,"fnc")||!word(1,"main")||!tok(2,Tok::LParen)||!tok(3,Tok::RParen)
        ||!tok(4,Tok::Colon)||!(word(5,"int")||word(5,"void"))||!tok(6,Tok::LBrace){
        return Err(denied("single explicit main envelope required"));
    }
    let mut depth=0usize;
    for (i,t) in tokens.iter().enumerate().skip(6){
        match &t.tok{
            Tok::LBrace=>{depth+=1;},
            Tok::RBrace=>{
                depth=depth.checked_sub(1).ok_or_else(||denied("unbalanced root"))?;
                if depth==0 && (i+2!=tokens.len()||!tok(i+1,Tok::Eof)){
                    return Err(denied("additional source declaration"));
                }
            },
            Tok::Eof if depth!=0=>return Err(denied("unterminated root")),
            _=>{},
        }
    }
    if depth!=0{return Err(denied("unterminated root"));}
    let p=Parser::new(tokens).parse_program()?;
    if p.funcs.len()!=1||!p.classes.is_empty()||!p.enums.is_empty()||!p.actors.is_empty()
        ||p.actor_interface.is_some(){return Err(denied("ambiguous source inventory"));}
    let f=&p.funcs[0];
    if f.name!="main"||!f.params.is_empty()||f.is_generator||f.is_suspending
        ||!matches!(f.ret,Type::Int|Type::Void)||f.body.len()!=1{
        return Err(denied("unsupported source root"));
    }
    match &f.body[0]{
        Stmt::Return(..)=>Ok(None),
        Stmt::Throw(..)=>Ok(Some(Kind::Throw)),
        Stmt::Raise(..)=>Ok(Some(Kind::Raise)),
        _=>Err(denied("single terminal source statement required")),
    }
}
pub(crate) fn from_checked(p:&TProgram,source:&str,guest:&[u8],unit:&str,origin:Option<Kind>)->R<Bundle>{
    if unit.is_empty()||unit.len()>512||!unit.bytes().all(|b|b.is_ascii_alphanumeric()||b"_./-".contains(&b))
        ||!crate::valid_index_unit(unit){return Err(denied("invalid logical unit"));}
    if p.main!=0||p.funcs.len()!=1||p.funcs[0].name!="main"||!p.funcs[0].params.is_empty(){
        return Err(denied("checked main identity mismatch"));
    }
    let c=error_path_census::from_checked(p,source,guest)?;
    let events=c.nodes.iter().enumerate().filter(|(_,n)|matches!(n.kind,Kind::Throw|Kind::Raise)).collect::<Vec<_>>();
    let event=match (origin,events.as_slice()){
        (None,[])=>None,
        (Some(k),[(id,n)]) if k==n.kind=>Some((*id,k)),
        _=>return Err(denied("source/IR event correspondence unavailable")),
    };
    validate_transfer(&c.nodes,event.map(|(id,_)|id))?;
    // Deliberately incomplete lexical inventory: source terminal event plus
    // a GAP for omitted lexical/operand facts. No call target is claimed.
    let mut sites=format!("atto-error-sites-v1\t{unit}\t{}\tCOMPATIBILITY\tPARTIAL\nF\t0\t0\t0\t6d61696e\nN\t-1\tROOT\nN\t0\tGAP\n",c.source_sha256);
    if let Some((_,k))=event{writeln!(sites,"N\t0\t{}",label(k)).unwrap();}
    writeln!(sites,"E\nZ\t1\t{}",2+usize::from(event.is_some())).unwrap();
    let calls=format!("atto-error-calls-v1\t{}\tPARTIAL\nZ\t0\n",hex_digest(sites.as_bytes()));
    let mut paths=format!("atto-path-outcomes-v1\t{}\t0\t0\tCLOSED\tPARTIAL\n",hex_digest(calls.as_bytes()));
    let mut edges=0;
    for (i,n) in c.nodes.iter().enumerate(){
        write!(paths,"N\t{i}\t{}",label(n.kind)).unwrap();
        for t in &n.targets{write!(paths,"\t{t}").unwrap();edges+=1;}
        paths.push('\n');
    }
    writeln!(paths,"Z\t{}\t{edges}",c.nodes.len()).unwrap();
    let mut obligations=format!("atto-path-obligations-v1\t{}\tPARTIAL\n",hex_digest(paths.as_bytes()));
    if let Some((id,k))=event{
        // Checked guest_error_message admits only unshadowed Error(string).
        // This digest is a source-bound backend-local spelling hint, NOT a
        // portable nominal type identity or evidence for claim/discharge.
        let hint=hex_digest(format!("atto-rust-unverified-constructor-v1\n{}\nError\n",c.source_sha256).as_bytes());
        writeln!(obligations,"O\t0\t{id}\t{}\t{hint}",label(k)).unwrap();
    }
    for (i,n) in c.nodes.iter().enumerate(){
        let action=match n.kind{
            Kind::Step=>"PASS",Kind::Throw|Kind::Raise=>"ISSUE\t0",
            Kind::Return=>"RETURN",Kind::Gap=>"GAP",
            Kind::Propagate if event.is_some()=>"TRANSFER\t0",
            Kind::Propagate=>return Err(denied("transfer without source event")),
        };
        writeln!(obligations,"N\t{i}\t{action}").unwrap();
    }
    writeln!(obligations,"Z\t{}\t{}",usize::from(event.is_some()),c.nodes.len()).unwrap();
    Ok(Bundle{source_sha256:c.source_sha256,guest_sha256:c.guest_sha256,sites,calls,paths,obligations})
}
fn label(k:Kind)->&'static str{
    match k{Kind::Step=>"STEP",Kind::Throw=>"THROW",Kind::Raise=>"RAISE",
        Kind::Return=>"RETURN",Kind::Propagate=>"PROPAGATE",Kind::Gap=>"GAP"}
}

/// Independently check every reachable transfer's history, not just the
/// presence of an event somewhere in the graph. No inferred disposition.
fn validate_transfer(nodes:&[error_path_census::Node],event:Option<usize>)->R<()>{
    if nodes.is_empty()||nodes.len()>256{return Err(denied("root graph budget"));}
    // The single-slot model cannot represent recurrence, hidden issue nodes,
    // malformed terminals or noncanonical edges. Check these independently
    // of the projection builder before trusting any history annotation.
    let mut indegree=vec![0usize;nodes.len()];
    let mut edges=0usize;
    let mut actual_event=None;
    for (id,n) in nodes.iter().enumerate(){
        if matches!(n.kind,Kind::Throw|Kind::Raise) && actual_event.replace(id).is_some(){
            return Err(denied("multiple issue nodes"));
        }
        let step=matches!(n.kind,Kind::Step|Kind::Throw|Kind::Raise);
        if step==n.targets.is_empty(){return Err(denied("invalid path terminal or step"));}
        if n.targets.windows(2).any(|w|w[0]>=w[1]){
            return Err(denied("noncanonical path edges"));
        }
        edges=edges.checked_add(n.targets.len()).ok_or_else(||denied("edge count overflow"))?;
        if edges>1024{return Err(denied("root graph edge budget"));}
        for &target in &n.targets{
            let d=indegree.get_mut(target).ok_or_else(||denied("invalid path endpoint"))?;
            *d+=1;
        }
    }
    if event!=actual_event{return Err(denied("issue node identity mismatch"));}
    let mut ready=std::collections::VecDeque::new();
    for (id,&d) in indegree.iter().enumerate(){if d==0{ready.push_back(id);}}
    let mut visited=0;
    while let Some(id)=ready.pop_front(){
        visited+=1;
        for &t in &nodes[id].targets{
            indegree[t]-=1;
            if indegree[t]==0{ready.push_back(t);}
        }
    }
    if visited!=nodes.len(){return Err(denied("recurring path unsupported"));}
    let mut seen=vec![[false;2];nodes.len()];
    let mut queue=std::collections::VecDeque::from([(0usize,false)]);
    seen[0][0]=true;
    while let Some((i,issued))=queue.pop_front(){
        let n=&nodes[i];
        let issued=issued||event==Some(i);
        if n.kind==Kind::Propagate&&!issued{return Err(denied("transfer has no issued error"));}
        for &target in &n.targets{
            let v=seen.get_mut(target).ok_or_else(||denied("invalid path endpoint"))?;
            let b=usize::from(issued);
            if !v[b]{v[b]=true;queue.push_back((target,issued));}
        }
    }
    if seen.iter().any(|s|!s[0]&&!s[1]){return Err(denied("unreachable path node"));}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    use crate::error_path_census::Node;
    fn n(kind:Kind,targets:&[usize])->Node{Node{kind,targets:targets.to_vec()}}
    #[test]
    fn transfer_must_be_dominated_by_issue(){
        let valid=[n(Kind::Step,&[1]),n(Kind::Throw,&[2]),n(Kind::Propagate,&[])];
        assert!(validate_transfer(&valid,Some(1)).is_ok());
        let bypass=[n(Kind::Step,&[1,2]),n(Kind::Throw,&[2]),n(Kind::Propagate,&[])];
        assert!(validate_transfer(&bypass,Some(1)).is_err());
        assert!(validate_transfer(&valid,None).is_err());
        let unreachable=[n(Kind::Return,&[]),n(Kind::Gap,&[])];
        assert!(validate_transfer(&unreachable,None).is_err());
    }
    #[test]
    fn wire_boundary_rejects_inconsistent_graphs_and_event_identity(){
        let valid=[n(Kind::Step,&[1,2]),n(Kind::Gap,&[]),n(Kind::Raise,&[3]),n(Kind::Propagate,&[])];
        assert!(validate_transfer(&valid,Some(2)).is_ok());
        assert!(validate_transfer(&valid,Some(1)).is_err());
        assert!(validate_transfer(&valid,Some(4)).is_err());
        assert!(validate_transfer(&valid,None).is_err());
        for (g,event) in [
            (vec![n(Kind::Return,&[0])],None),
            (vec![n(Kind::Step,&[])],None),
            (vec![n(Kind::Step,&[1,1]),n(Kind::Return,&[])],None),
            (vec![n(Kind::Step,&[2,1]),n(Kind::Return,&[]),n(Kind::Gap,&[])],None),
            (vec![n(Kind::Step,&[1]),n(Kind::Step,&[0,2]),n(Kind::Return,&[])],None),
            (vec![n(Kind::Return,&[]),n(Kind::Step,&[1])],None),
            (vec![n(Kind::Throw,&[1]),n(Kind::Raise,&[2]),n(Kind::Propagate,&[])],Some(0)),
            (vec![n(Kind::Step,&[1]),n(Kind::Return,&[]),n(Kind::Gap,&[])],None),
        ]{assert!(validate_transfer(&g,event).is_err(),"{g:?}");}
        let mut wide=vec![n(Kind::Step,&(1..256).collect::<Vec<_>>());5];
        wide.resize(256,n(Kind::Return,&[]));
        assert!(validate_transfer(&wide,None).is_err());
    }
    #[test]
    fn source_root_rejects_ambiguous_declarations(){
        for source in [
            "fnc helper(): int { return 1; } fnc main(): int { return 42; }",
            "fnc main(): int { return 42; } fnc other(): int { return 1; }",
            "fnc main(): int { let x = 42; return x; }",
            "fnc main(int x): int { return x; }",
        ]{assert!(source_root(source).is_err(),"{source}");}
        assert_eq!(source_root("fnc main(): int { return 42; }").unwrap(),None);
    }
    #[test]
    fn independently_rejects_invalid_graph_before_history(){
        for (graph,event) in [
            (vec![n(Kind::Step,&[1]),n(Kind::Throw,&[1])],Some(1)),
            (vec![n(Kind::Step,&[1,2]),n(Kind::Return,&[2]),n(Kind::Gap,&[])],None),
            (vec![n(Kind::Step,&[1,1]),n(Kind::Return,&[])],None),
            (vec![n(Kind::Step,&[2,1]),n(Kind::Return,&[]),n(Kind::Gap,&[])],None),
            (vec![n(Kind::Step,&[1]),n(Kind::Step,&[])],None),
            (vec![n(Kind::Step,&[2]),n(Kind::Gap,&[])],None),
            (vec![n(Kind::Throw,&[1]),n(Kind::Raise,&[2]),n(Kind::Return,&[])],Some(0)),
            (vec![n(Kind::Step,&[1]),n(Kind::Propagate,&[])],Some(0)),
        ]{assert!(validate_transfer(&graph,event).is_err(),"{graph:?}");}
    }

}
