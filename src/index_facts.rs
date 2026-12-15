//! Pilot host-side semantic facts from production checked typed IR.
//! No guest imports, runtime metadata or SQLite dependency.
use crate::{ast::{Type,Stmt},check::{self,TE,TExpr,TStmt},diag::{Diagnostic,Pos}};
use std::collections::{BTreeMap,BTreeSet};
use std::fmt::Write as _;
type R<T> = Result<T,Diagnostic>;
fn unsupported(reason:&str)->Diagnostic {Diagnostic::new(Pos{line:1,col:1},"E_INDEX_UNSUPPORTED",reason)}
fn scalar(t:Type)->bool {matches!(t,Type::Int|Type::Bool)}
fn hex(s:&str)->String {let mut out=String::new();for b in s.bytes(){write!(out,"{b:02x}").unwrap();}out}
fn quote(s:&str)->String {
    let mut out=String::from("\"");
    for c in s.chars(){match c {
        '"'=>out.push_str("\\\""),'\\'=>out.push_str("\\\\"),
        c if c<'\u{20}'=>{write!(out,"\\u{:04x}",c as u32).unwrap();},
        c=>out.push(c),
    }}
    out.push('"');out
}
#[derive(Default)]
struct Facts {nodes:Vec<String>,edges:Vec<String>}
impl Facts {
    fn budget(&self)->R<()> {
        if self.nodes.len()+self.edges.len()>30000{Err(unsupported("fact budget"))}else{Ok(())}
    }
    fn node(&mut self,id:&str,kind:&str,name:&str,evidence:&str)->R<()> {
        self.nodes.push(format!("{{\"id\":{},\"kind\":{},\"name\":{},\"evidence\":{}}}",quote(id),quote(kind),quote(name),quote(evidence)));
        self.budget()
    }
    fn edge(&mut self,source:&str,target:&str,kind:&str,certainty:&str,site:&str)->R<()> {
        self.edges.push(format!("{{\"source\":{},\"target\":{},\"kind\":{},\"certainty\":{},\"evidence\":{}}}",quote(source),quote(target),quote(kind),quote(certainty),quote(site)));
        self.budget()
    }
}
fn expr(e:&TE,site:&str,root:&str,env:&BTreeMap<u32,(String,String)>,funcs:&[(String,usize)],facts:&mut Facts,depth:usize)->R<String> {
    if depth>64 || !scalar(e.ty) {return Err(unsupported("expression profile"));}
    match &e.e {
        TExpr::I64(_)|TExpr::Bool(_)=>facts.node(site,"literal","literal",site)?,
        TExpr::Local(slot)=>{
            let (id,name)=env.get(slot).ok_or_else(||unsupported("unknown typed slot"))?;
            facts.node(site,"read",name,site)?;
            facts.edge(site,id,"READS","EXACT",site)?;
            facts.edge(site,id,"DERIVED_FROM","EXACT",site)?;
        }
        TExpr::Bin(_,l,r)=>{
            facts.node(site,"expression","binary",site)?;
            let l=expr(l,&format!("{site}/left"),root,env,funcs,facts,depth+1)?;
            let r=expr(r,&format!("{site}/right"),root,env,funcs,facts,depth+1)?;
            facts.edge(site,&l,"DERIVED_FROM","MAY",site)?;
            facts.edge(site,&r,"DERIVED_FROM","MAY",site)?;
        }
        TExpr::Call(index,args)=>{
            let (target,arity)=funcs.get(*index as usize).ok_or_else(||unsupported("unknown checked callee"))?;
            if args.len()!=*arity{return Err(unsupported("call arity"));}
            facts.node(site,"call","direct",site)?;
            facts.edge(root,target,"CALLS","MAY",site)?;
            facts.edge(site,&format!("{target}/return"),"DERIVED_FROM","MAY",site)?;
            for (i,arg) in args.iter().enumerate(){
                let value=expr(arg,&format!("{site}/arg/{i}"),root,env,funcs,facts,depth+1)?;
                facts.edge(site,&value,"DERIVED_FROM","MAY",site)?;
                facts.edge(&format!("{target}/param/{i}"),&value,"PASSED_AS","MAY",site)?;
            }
        }
        _=>return Err(unsupported("unsupported typed expression")),
    }
    Ok(site.to_owned())
}
/// Returns one JSON Unit, not a complete delta. Workspace/target/compiler
/// identity belongs to the caller's configuration fingerprint.
pub fn emit(source:&str,key:&str)->R<String>{
    if source.len()>crate::SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') || key.trim().is_empty() || key.encode_utf16().count()>512 || key.contains('\0'){
        return Err(unsupported("source or unit key limit"));
    }
    let parsed=crate::parser::Parser::new(crate::lexer::lex(source)?).parse_program()?;
    if !parsed.classes.is_empty()||!parsed.contracts.is_empty()||!parsed.enums.is_empty()||!parsed.actors.is_empty()||
        parsed.actor_interface.is_some()||!parsed.type_names.is_empty()||!parsed.array_types.is_empty(){
        return Err(unsupported("closed scalar root functions required"));
    }
    let mut names=BTreeSet::new();
    for f in &parsed.funcs{
        if !names.insert(f.name.as_str())||f.is_generator||f.is_suspending||f.declared_effects.is_some()||
            !scalar(f.ret)||f.params.iter().any(|p|!scalar(p.ty)||p.mutable||p.omittable||p.none_default.is_some()||p.omission_default.is_some()){
            return Err(unsupported("unsupported declaration profile"));
        }
        if f.body.iter().any(|s|!matches!(s,Stmt::Bind{..}|Stmt::Return(Some(_),_))){
            return Err(unsupported("straight-line bindings and returns only"));
        }
    }
    let typed=check::check(&parsed)?;
    if typed.funcs.len()!=parsed.funcs.len()||typed.heap||typed.strings||typed.guest_eh||
        typed.raise_tag||typed.catch_depth||typed.task_main||!typed.imports.is_empty()||
        !typed.actors.is_empty()||!typed.tasks.is_empty()||!typed.generators.is_empty()||!typed.globals.is_empty(){
        return Err(unsupported("unexpected typed program profile"));
    }
    let unit=format!("unit:{}",hex(key));
    let funcs:Vec<_>=typed.funcs.iter().map(|f|(format!("{unit}/fn/{}",hex(&f.name)),f.params.len())).collect();
    let mut facts=Facts::default();
    for (i,(f,source_fn)) in typed.funcs.iter().zip(&parsed.funcs).enumerate(){
        if f.name!=source_fn.name||f.params.len()!=source_fn.params.len()||
            f.ret!=source_fn.ret||f.body.len()!=source_fn.body.len()||
            f.locals.iter().any(|&t|!scalar(t)){
            return Err(unsupported("typed/source shape mismatch"));
        }
        let root=&funcs[i].0;
        facts.node(root,"function",&f.name,&format!("{root}/checked-declaration"))?;
        facts.node(&format!("{root}/return"),"return",&f.name,&format!("{root}/checked-return"))?;
        let mut env=BTreeMap::new();
        for (j,p) in source_fn.params.iter().enumerate(){
            let id=format!("{root}/param/{j}");
            if f.params[j]!=p.ty{return Err(unsupported("parameter type mismatch"));}
            facts.node(&id,"parameter",&p.name,&id)?;
            env.insert(j as u32,(id,p.name.clone()));
        }
        let mut returned=false;
        for (j,(stmt,source_stmt)) in f.body.iter().zip(&source_fn.body).enumerate(){
            if returned{return Err(unsupported("statement after return"));}
            let site=format!("{root}/stmt/{j}");
            match (stmt,source_stmt){
                (TStmt::Set(slot,v),Stmt::Bind{name,..})=>{
                    if env.contains_key(slot)||(*slot as usize)<f.params.len()||(*slot as usize)>=f.params.len()+f.locals.len(){
                        return Err(unsupported("unexpected typed binding slot"));
                    }
                    let id=expr(v,&format!("{site}/init"),root,&env,&funcs,&mut facts,0)?;
                    facts.node(&site,"binding",name,&site)?;
                    facts.edge(&site,&id,"DERIVED_FROM","EXACT",&site)?;
                    env.insert(*slot,(site,name.clone()));
                }
                (TStmt::Return(Some(v)),Stmt::Return(Some(_),_))=>{
                    let id=expr(v,&format!("{site}/value"),root,&env,&funcs,&mut facts,0)?;
                    facts.edge(&format!("{root}/return"),&id,"DERIVED_FROM","EXACT",&site)?;
                    returned=true;
                }
                _=>return Err(unsupported("lowered statement shape")),
            }
        }
        if !returned{return Err(unsupported("missing return"));}
    }
    let fingerprint=crate::sha256::hex_digest(format!("rust-checked-scalar-v0\0{source}").as_bytes());
    Ok(format!("{{\"id\":{},\"fingerprint\":{},\"dependencies\":[],\"nodes\":[{}],\"edges\":[{}]}}",
        quote(&unit),quote(&fingerprint),facts.nodes.join(","),facts.edges.join(",")))
}

/// Separate library pilot; never emitted by the existing facts-v0 CLI.
/// Identity values are caller-declared, not authenticated build provenance.
/// Only checked name-first scalar declarations with literal types or explicit
/// infer and brace bodies are supported; do not fabricate spans for other forms.
pub fn emit_return_clause_report(
    source: &str, unit: &str, compiler_git_sha: &str,
    config_sha256: &str, snapshot_sha256: &str,
) -> R<String> {
    fn valid_hex(s: &str, lengths: &[usize]) -> bool {
        lengths.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && s.bytes().any(|b| b != b'0')
    }
    if source.len() > 64 * 1024 || unit.len() > 512 || unit.contains(':') || unit.contains('\\')
        || unit.chars().any(char::is_control)
        || unit.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        || !valid_hex(compiler_git_sha, &[40, 64])
        || !valid_hex(config_sha256, &[64]) || !valid_hex(snapshot_sha256, &[64]) {
        return Err(unsupported("invalid return-clause pilot identity or source budget"));
    }
    // Retain the original closed scalar exporter admission checks; this
    // rejects unsupported typed IR even if the parser captured a span.
    let _ = emit(source, unit)?;
    // Also require ordinary production admission; direct checked-IR extraction
    // is a restricted host projection, not a substitute for compiler admission.
    let _ = crate::compile(source)?;
    let mut parser = crate::parser::Parser::new(crate::lexer::lex(source)?);
    parser.collect_return_clause_sites();
    let parsed = parser.parse_program()?;
    let typed = check::check(&parsed)?;
    let sites = parser.return_clause_sites();
    if sites.len() != typed.funcs.len() || sites.len() > 512 {
        return Err(unsupported("return-clause provenance incomplete"));
    }
    // Lexer positions are 1-based Unicode scalar columns, not byte columns.
    // Build the exact map from the unchanged source, including CRLF and comments.
    let mut offsets = BTreeMap::new();
    let (mut line, mut col) = (1u32, 1u32);
    for (offset, ch) in source.char_indices() {
        offsets.insert((line, col), offset);
        if ch == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    let offset = |p: Pos| -> R<usize> {
        offsets.get(&(p.line, p.col)).copied().ok_or_else(|| unsupported("unmapped parser position"))
    };
    let mut facts = Vec::new();
    for (site, function) in sites.iter().zip(&typed.funcs) {
        let expected = match function.ret {
            Type::Int => "int", Type::Bool => "bool",
            _ => return Err(unsupported("unsupported checked return type")),
        };
        let inferred = site.type_text == "infer";
        if site.name != function.name || (!inferred && site.type_text != expected) {
            return Err(unsupported("return-clause checked identity mismatch"));
        }
        let start = offset(site.clause_start)?;
        let type_start = offset(site.type_start)?;
        let end = type_start + site.type_text.len();
        let body_start = offset(site.body_start)?;
        let body_close = offset(site.body_close)?;
        let body_end = body_close + 1;
        let marker = if matches!(site.spelling, "colon" | "named-infer-colon") { ":" } else { "->" };
        if start + marker.len() > type_start || end > body_start || body_start >= body_close
            || source.get(start..start + marker.len()) != Some(marker)
            || source.get(type_start..end) != Some(site.type_text)
            || source.get(body_start..body_start + 1) != Some("{")
            || source.get(body_close..body_end) != Some("}") {
            return Err(unsupported("return-clause parser/source span mismatch"));
        }
        let owner = format!("unit:{}/fn/{}", hex(unit), hex(&function.name));
        if owner.len() > 512 { return Err(unsupported("return-clause owner identity exceeds consumer budget")); }
        let ty = quote(&format!("type:{expected}"));
        let declared = if inferred { "null" } else { ty.as_str() };
        facts.push(format!(
            "{{\"owner_id\":{},\"owner_kind\":\"callable\",\"declared_type_id\":{declared},\"resolved_type_id\":{ty},\"spelling\":{},\"clause_span\":{{\"start\":{start},\"end\":{end}}},\"body_span\":{{\"start\":{body_start},\"end\":{body_end}}},\"return_destination\":\"CALLABLE_RETURN\",\"carrier_type_id\":null,\"effects\":\"UNKNOWN\",\"ownership\":\"UNKNOWN\"}}",
            quote(&owner), quote(site.spelling)));
    }
    let identity = format!(
        "{{\"unit\":{},\"source_sha256\":{},\"compiler\":\"atto-rs\",\"compiler_git_sha\":{},\"config_sha256\":{},\"snapshot_sha256\":{}}}",
        quote(unit), quote(&crate::sha256::hex_digest(source.as_bytes())), quote(compiler_git_sha),
        quote(config_sha256), quote(snapshot_sha256));
    let report = format!("{{\"schema\":\"atto-return-clause-facts-pilot-v1\",\"identity\":{identity},\"outcome\":\"accepted\",\"facts\":[{}]}}", facts.join(","));
    // Keep the producer within the consumer's library request envelope.
    // Our JSON escaping is conservative for control characters. Reserve
    // space for the independently supplied matching expected identity.
    if report.len() + identity.len() + quote(source).len() + 64 > 512 * 1024 {
        return Err(unsupported("return-clause report exceeds consumer request budget"));
    }
    Ok(report)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn checked_direct_calls_and_binding_lineage(){
        let source="fnc identity(int input) -> int { return input; } pub fnc main() -> int { let int raw = 42; let int renamed = identity(raw); return renamed; }";
        let facts=emit(source,"main.atto").unwrap();
        assert_eq!(facts,emit(source,"main.atto").unwrap());
        assert!(facts.contains("\"kind\":\"CALLS\""));
        assert!(facts.contains("\"kind\":\"DERIVED_FROM\""));
        assert!(facts.contains("\"name\":\"renamed\""));
        assert!(facts.contains("unit:6d61696e2e6174746f/fn/6d61696e"));
    }
    #[test]
    fn checked_return_report_captures_original_utf8_ranges_and_type_ids() {
        let source = "/* é */ fnc identity(int x) : int { return x; }\r\npub fnc main() -> int { return identity(42); }";
        let report = emit_return_clause_report(source, "main.atto", &"a".repeat(40),
            &"b".repeat(64), &"c".repeat(64)).unwrap();
        assert_eq!(report, emit_return_clause_report(source, "main.atto", &"a".repeat(40),
            &"b".repeat(64), &"c".repeat(64)).unwrap());
        for (clause, body, spelling) in [
            (": int", "{ return x; }", "colon"),
            ("-> int", "{ return identity(42); }", "named-arrow"),
        ] {
            let start = source.find(clause).unwrap();
            let end = start + clause.len();
            let bs = source.find(body).unwrap();
            let be = bs + body.len();
            assert!(report.contains(&format!("\"spelling\":\"{spelling}\",\"clause_span\":{{\"start\":{start},\"end\":{end}}},\"body_span\":{{\"start\":{bs},\"end\":{be}}}")));
        }
        assert_eq!(report.matches("\"resolved_type_id\":\"type:int\"").count(), 2);
        assert!(report.contains(&crate::sha256::hex_digest(source.as_bytes())));
    }

    #[test]
    fn explicit_named_infer_reports_checked_type_without_declared_type() {
        let source = "fnc truth(): infer { return true; } pub fnc main() -> infer { return 42; }";
        let report = emit_return_clause_report(source, "main.atto", &"a".repeat(40),
            &"b".repeat(64), &"c".repeat(64)).unwrap();
        for (clause, body, spelling, ty) in [
            (": infer", "{ return true; }", "named-infer-colon", "bool"),
            ("-> infer", "{ return 42; }", "named-infer-arrow", "int"),
        ] {
            let start = source.find(clause).unwrap();
            let end = start + clause.len();
            let bs = source.find(body).unwrap();
            let be = bs + body.len();
            assert!(report.contains(&format!("\"declared_type_id\":null,\"resolved_type_id\":\"type:{ty}\",\"spelling\":\"{spelling}\",\"clause_span\":{{\"start\":{start},\"end\":{end}}},\"body_span\":{{\"start\":{bs},\"end\":{be}}}")));
        }
        assert!(emit_return_clause_report(source, &"x".repeat(300), &"a".repeat(40),
            &"b".repeat(64), &"c".repeat(64)).is_err());
    }

    #[test]
    fn return_report_does_not_publish_unchecked_or_unlocated_facts() {
        for source in [
            "pub fnc main(): int { return true; }",
            "pub fnc main(): int { return missing; }",
            "pub fnc main(): int { if true { return 42; } return 0; }",
            "pub fnc main(): int { const fnc callback = || : int -> 42; return callback(); }",
        ] {
            assert!(emit_return_clause_report(source, "main.atto", &"a".repeat(40),
                &"b".repeat(64), &"c".repeat(64)).is_err(), "{source}");
        }
        assert!(emit_return_clause_report("pub fnc main(): int { return 42; }", "../main.atto",
            &"a".repeat(40), &"b".repeat(64), &"c".repeat(64)).is_err());
    }

    #[test] fn invalid_or_unmodeled_programs_are_rejected(){
        assert!(emit("pub fnc main() -> int { return missing; }","main.atto").is_err());
        assert!(emit("pub fnc main() -> int { if true { return 1; } return 2; }","main.atto").is_err());
    }
}
