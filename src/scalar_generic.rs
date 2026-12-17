//! Bounded scalar generic specialization before the production Rust parser.
//! This does not implement general generics. Only braced, source-local
//! named callables with one unconstrained type parameter are eligible.
//! Every instantiated body is checked by the normal parser and Wasm backend.

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token, MAX_TOKENS};
use std::collections::BTreeMap;

const MAX_GENERIC_FUNCTIONS: usize = 16;
const MAX_INSTANCES: usize = 64;

#[derive(Clone)]
struct Template {
    name: String,
    parameter: String,
    start: usize,
    end: usize,
    name_offset: usize,
    source: Vec<Token>,
    pos: Pos,
}

fn word(t: &Token) -> Option<&str> {
    if let Tok::Ident(s) = &t.tok {
        Some(s)
    } else {
        None
    }
}

fn error(pos: Pos, code: &'static str, why: &str) -> Diagnostic {
    Diagnostic::new(pos, code, why)
}

fn pair(tokens: &[Token], at: usize, open: Tok, close: Tok) -> Option<usize> {
    if tokens.get(at)?.tok != open {
        return None;
    }
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(at) {
        if token.tok == open {
            depth += 1;
        }
        if token.tok == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        if token.tok == Tok::Eof {
            return None;
        }
    }
    None
}

fn scalar(t: &Token) -> Option<&'static str> {
    match word(t)? {
        "int" => Some("int"),
        "float" | "f64" => Some("float"),
        "bool" | "boolean" => Some("bool"),
        "string" | "String" => Some("string"),
        _ => None,
    }
}

// Only this bounded signature profile is understood. Even a proven direct
// return is rejected until typed loan lowering and actual guest emission exist.
// This runs on lexed tokens (never raw text or a string/comment payload).
fn explicit_lifetime_signature(tokens: &[Token], begin: usize, end: usize) -> Diagnostic {
    let pos = tokens[begin].pos;
    let unsupported = || error(pos, "E_LIFETIME_GUEST_UNSUPPORTED",
        "generic shared-return signature requires typed borrow-result guest lowering");
    let invalid = |why: &str| error(pos, "E_LIFETIME", why);
    let mut types = Vec::<&str>::new();
    let mut regions = Vec::<&str>::new();
    let mut p = begin;
    while p < end {
        let Some(name) = tokens.get(p).and_then(word) else { return invalid("expected generic binder"); };
        if matches!(name, "lt" | "lifetime") && tokens.get(p+1).is_some_and(|t| t.tok == Tok::Bang) {
            let bang = &tokens[p+1];
            let Some(id) = tokens.get(p+2).and_then(word) else { return invalid("expected lifetime binder identifier"); };
            let id_pos = tokens[p+2].pos;
            if bang.pos.line != tokens[p].pos.line || bang.pos.col != tokens[p].pos.col + name.chars().count() as u32
                || (id_pos.line == bang.pos.line && id_pos.col <= bang.pos.col + 1) {
                return invalid("lifetime binder requires contiguous bang and a separator");
            }
            if id == "static" || crate::parser::is_reserved(id) || regions.contains(&id) {
                return invalid("duplicate or reserved lifetime binder");
            }
            regions.push(id); p += 3;
        } else {
            if scalar(&tokens[p]).is_some() || crate::parser::is_reserved(name) || types.contains(&name) {
                return invalid("invalid generic type binder");
            }
            types.push(name); p += 1;
        }
        if p == end { break; }
        if tokens.get(p).is_none_or(|t| t.tok != Tok::Comma) || p+1 >= end {
            return invalid("malformed generic binder list");
        }
        p += 1;
    }
    if regions.len() > 64 || types.len() > 4 {
        return error(pos, "E_SOURCE_LIMIT", "too many lifetime/type binders");
    }
    // Deliberately admit only simple Borrow<T, lt=a> type syntax for this
    // diagnostic profile. All other types/body forms remain unsupported.
    let at = |j: usize| tokens.get(j).map(|t| &t.tok);
    let w = |j: usize| tokens.get(j).and_then(word);
    let borrow = |j: usize| -> Result<(usize, usize), Diagnostic> {
        if w(j) != Some("Borrow") || at(j+1) != Some(&Tok::Lt)
            || at(j+3) != Some(&Tok::Comma) || w(j+4) != Some("lt")
            || at(j+5) != Some(&Tok::Assign) || at(j+7) != Some(&Tok::Gt) {
            return Err(unsupported());
        }
        let ty = w(j+2).and_then(|v| types.iter().position(|x| *x == v))
            .ok_or_else(|| invalid("unknown generic pointee type"))?;
        let lt = w(j+6).and_then(|v| regions.iter().position(|x| *x == v))
            .ok_or_else(|| invalid("unbound lifetime or unproved static lifetime"))?;
        Ok((ty, lt))
    };
    p = end + 1;
    if at(p) != Some(&Tok::LParen) { return unsupported(); }
    p += 1;
    let mut params = Vec::<(&str, usize, usize)>::new();
    loop {
        let (ty, lt) = match borrow(p) { Ok(x) => x, Err(e) => return e };
        let Some(name) = w(p+8) else { return unsupported(); };
        if params.iter().any(|x| x.0 == name) { return invalid("duplicate parameter"); }
        if params.len() == 64 { return error(pos, "E_SOURCE_LIMIT", "too many borrowed inputs"); }
        params.push((name,ty,lt));
        p += 9;
        if at(p) == Some(&Tok::RParen) { p += 1; break; }
        if at(p) != Some(&Tok::Comma) { return unsupported(); }
        p += 1;
    }
    if !matches!(at(p), Some(Tok::Colon | Tok::Arrow)) { return unsupported(); }
    let (result_ty, result_lt) = match borrow(p+1) { Ok(x) => x, Err(e) => return e };
    p += 9;
    if at(p) != Some(&Tok::LBrace) || w(p+1) != Some("return")
        || at(p+3) != Some(&Tok::Semi) || at(p+4) != Some(&Tok::RBrace) {
        return unsupported();
    }
    let Some(origin) = w(p+2).and_then(|v| params.iter().position(|x| x.0 == v)) else {
        return invalid("return is not an original borrowed parameter");
    };
    if params[origin].1 != result_ty { return invalid("returned pointee type differs"); }
    use crate::lifetime_regions_v1::{instantiate_shared_return, CallLifetimeError, InputLoanRegion, SharedReturnSignature};
    let binders: Vec<_> = params.iter().map(|x| x.2).collect();
    let sig = SharedReturnSignature { binders: regions.len(), input_binders: &binders,
        result_binder: result_lt, result_origins: &[origin], outlives: &[] };
    let args = vec![InputLoanRegion {required: 0, allowed: 1}; params.len()];
    match instantiate_shared_return(1, &sig, &args, 0) {
        Ok(_) => unsupported(),
        Err(CallLifetimeError::UnprovenOrigin) => invalid("returned parameter lifetime is not universally justified"),
        Err(_) => invalid("invalid lifetime signature facts"),
    }
}

fn template_at(tokens: &[Token], i: usize) -> Result<Option<Template>, Diagnostic> {
    if word(&tokens[i]) != Some("fnc") {
        return Ok(None);
    }
    let Some(name) = tokens.get(i + 1).and_then(word) else {
        return Ok(None);
    };
    if tokens.get(i + 2).map(|t| &t.tok) != Some(&Tok::Lt) {
        return Ok(None);
    }
    // Detect lifetime kind syntax before scalar generic template rewriting.
    // No lifetime binder is erased or interpreted as a scalar type.
    if let Some(end) = tokens.iter().enumerate().skip(i+3).take(280)
        .take_while(|(_,t)| !matches!(t.tok, Tok::LParen | Tok::LBrace | Tok::Semi | Tok::Eof))
        .find_map(|(j,t)| (t.tok == Tok::Gt).then_some(j)) {
        if (i+3..end).any(|j| matches!(tokens.get(j).and_then(word), Some("lt" | "lifetime"))
            && tokens.get(j+1).is_some_and(|t| t.tok == Tok::Bang)) {
            return Err(explicit_lifetime_signature(tokens, i+3, end));
        }
    }
    let parameter = tokens
        .get(i + 3)
        .and_then(word)
        .ok_or_else(|| error(tokens[i].pos, "E_UNSUPPORTED", "generic type parameter required"))?;
    if tokens.get(i + 4).map(|t| &t.tok) != Some(&Tok::Gt) || tokens.get(i + 5).map(|t| &t.tok) != Some(&Tok::LParen) {
        return Err(error(
            tokens[i].pos,
            "E_UNSUPPORTED",
            "browser generics require one unconstrained type parameter",
        ));
    }
    if scalar(&tokens[i + 3]).is_some() || name == parameter || crate::parser::is_reserved(parameter) {
        return Err(error(
            tokens[i + 3].pos,
            "E_TYPE",
            "generic type parameter conflicts with a reserved type or function name",
        ));
    }
    let params_end =
        pair(tokens, i + 5, Tok::LParen, Tok::RParen).ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic parameters"))?;
    let mut body = params_end + 1;
    while body < tokens.len() && tokens[body].tok != Tok::LBrace {
        if matches!(tokens[body].tok, Tok::Semi | Tok::ColonColon | Tok::Eof) {
            return Err(error(tokens[i].pos, "E_UNSUPPORTED", "generic function needs a braced body"));
        }
        body += 1;
    }
    if body == tokens.len() {
        return Err(error(tokens[i].pos, "E_SYNTAX", "generic function body missing"));
    }
    let end = pair(tokens, body, Tok::LBrace, Tok::RBrace).ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic body"))? + 1;
    let mut start = i;
    if i > 0 && word(&tokens[i - 1]) == Some("pure") {
        start -= 1;
    }
    if start > 0 && word(&tokens[start - 1]) == Some("pub") {
        start -= 1;
    }
    Ok(Some(Template {
        name: name.into(),
        parameter: parameter.into(),
        start,
        end,
        name_offset: i + 1 - start,
        source: tokens[start..end].to_vec(),
        pos: tokens[i].pos,
    }))
}

fn context(tokens: &[Token], at: usize, end: usize) -> Option<&'static str> {
    let next = end + 1;
    if tokens.get(next).map(|t| &t.tok) == Some(&Tok::Colon) || tokens.get(next).and_then(word) == Some("as") {
        // A plain ternary colon is not a type-ascription operator.
        let mut nesting = 0usize;
        for t in tokens[..at].iter().rev() {
            match t.tok {
                Tok::RParen => nesting += 1,
                Tok::LParen if nesting > 0 => nesting -= 1,
                Tok::Semi | Tok::LBrace if nesting == 0 => break,
                Tok::Question if nesting == 0 => return None,
                _ => {}
            }
        }
        return tokens.get(next + 1).and_then(scalar);
    }
    // Direct typed binding: val/let/const result: T = foo(args).
    let before = &tokens[..at];
    let begin = before
        .iter()
        .rposition(|t| matches!(t.tok, Tok::Semi | Tok::LBrace))
        .map_or(0, |n| n + 1);
    let head = &before[begin..];
    if head.len() == 5
        && matches!(&head[0].tok, Tok::Ident(w) if matches!(w.as_str(), "val" | "let" | "const"))
        && matches!(&head[1].tok, Tok::Ident(_))
        && head[2].tok == Tok::Colon
        && head[4].tok == Tok::Assign
    {
        return scalar(&head[3]);
    }
    None
}

// A colon in the value arm of a ternary is not an ascription marker.
// Conservatively decline ambiguous body colons in the bounded token pass;
// ordinary typed syntax remains the responsibility of the parser.
fn possible_ternary_colon(tokens: &[Token], colon: usize) -> bool {
    let mut depth = 0usize;
    for token in tokens[..colon].iter().rev() {
        match token.tok {
            Tok::RParen => depth += 1,
            Tok::LParen if depth > 0 => depth -= 1,
            Tok::LParen | Tok::Semi | Tok::LBrace if depth == 0 => break,
            Tok::Question if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn specialize(template: &Template, to: &str, private_name: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut result = template.source.clone();
    result[template.name_offset].tok = Tok::Ident(private_name.into());
    result.drain(template.name_offset + 1..template.name_offset + 4);
    // Do not use a global identifier substitution: a type parameter is not
    // a value binding, a member name, a function name, or a capture.
    // Only scoped type positions in this bounded profile are admitted.
    let params_end = pair(&result, template.name_offset + 1, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(template.pos, "E_SYNTAX", "generic formal parameter list is unclosed"))?;
    for i in 0..result.len() {
        if word(&result[i]) != Some(template.parameter.as_str()) {
            continue;
        }
        let marker_type = i > 0 && (word(&result[i - 1]) == Some("as")
            || (result[i - 1].tok == Tok::Colon
                && (i <= params_end + 2 || !possible_ternary_colon(&result, i - 1))));
        let type_first_formal = i > template.name_offset + 1
            && i < params_end
            && matches!(result[i - 1].tok, Tok::LParen | Tok::Comma)
            && matches!(result.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_)));
        if !marker_type && !type_first_formal {
            return Err(error(
                result[i].pos,
                "E_GENERIC_SCOPE",
                "generic type parameter used as a value or unsupported type position",
            ));
        }
        result[i].tok = Tok::Ident(to.into());
    }
    if word(&result[0]) == Some("pub") {
        result.remove(0);
    }
    Ok(result)
}

// Diagnostic-only projection for a deliberately limited mixed-nominal profile.
// The normal checker owns lexical lookup and type-versus-value classification.
// Never use a successful projection as evidence that generic execution is valid.
// The dummy scalar choice is only for a rejection probe, not type inference.
fn mixed_nominal_value_diagnostic(tokens: &[Token], templates: &[Template]) -> Option<Diagnostic> {
    let [template] = templates else { return None };
    // Do not project programs whose authority, nominal identities, or method
    // resolution require another lowering pass. Unknown cases keep E_UNSUPPORTED.
    if tokens.iter().any(|t| matches!(word(t),
        Some("import" | "use" | "module" | "namespace" | "export" | "actor" |
             "state" | "enum" | "trait" | "struct" | "interface" | "declare" |
             "mtd" | "constructor"))) {
        return None;
    }
    let private_name = "__atto_generic_diagnostic_only";
    if tokens.iter().any(|t| word(t) == Some(private_name)) {
        return None;
    }
    // No recursion, higher-order use, or synthetic call-site inference.
    if template.source.iter().enumerate().any(|(i, t)|
        i != template.name_offset && word(t) == Some(template.name.as_str())) {
        return None;
    }
    let instance = specialize(template, "int", private_name).ok()?;
    let mut projected = Vec::with_capacity(tokens.len());
    let mut positions = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if i == template.start {
            projected.extend_from_slice(&instance);
            i = template.end;
            continue;
        }
        if word(&tokens[i]) == Some(template.name.as_str()) {
            // Every remaining occurrence must be a plain direct unary call.
            // A binder, member, explicit type argument or nontrivial expression
            // is outside this diagnostic-only subset.
            if i == 0 || matches!(tokens[i - 1].tok, Tok::Dot | Tok::ColonColon) ||
                tokens.get(i + 1).map(|t| &t.tok) != Some(&Tok::LParen) ||
                tokens.get(i + 2).and_then(word).is_none() ||
                tokens.get(i + 3).map(|t| &t.tok) != Some(&Tok::RParen) {
                return None;
            }
            positions.push(tokens[i + 2].pos);
            projected.push(Token { tok: Tok::Ident(private_name.into()), pos: tokens[i].pos });
        } else {
            projected.push(tokens[i].clone());
        }
        i += 1;
    }
    if positions.is_empty() || projected.len() > MAX_TOKENS {
        return None;
    }
    let program = crate::parser::Parser::new(projected).parse_program().ok()?;
    let diagnostic = crate::check::check(&program).err()?;
    // Only propagate an ordinary checker type-as-value rejection at an
    // original bare argument position. Discard all other probe outcomes.
    if diagnostic.code == "E_TYPE_NOT_VALUE" && positions.contains(&diagnostic.pos) {
        Some(diagnostic)
    } else {
        None
    }
}

/// Rewrites direct generic invocations into source-local monomorphic instances.
/// Underconstrained calls and unverified uninstantiated bodies fail closed.
fn lower_shared_identity_guest(tokens: &[Token]) -> Option<Vec<Token>> {
    use std::collections::BTreeSet;
    let w = |i:usize| tokens.get(i).and_then(word);
    let at = |i:usize| tokens.get(i).map(|t| &t.tok);
    let identifier = |i:usize| -> Option<&str> {
        let id=w(i)?;
        (!crate::parser::is_reserved(id) && scalar(&tokens[i]).is_none()).then_some(id)
    };
    let mut p=0;
    let mut classes=BTreeMap::<&str,&str>::new();
    // Keep all class declarations verbatim for actual parser and checker.
    // One public scalar field, no constructor effects or callable shadowing.
    while w(p)==Some("define") && w(p+1)==Some("class") {
        let class=identifier(p+2)?;
        let field=identifier(p+7)?;
        if w(p+3)!=Some("as") || w(p+4)!=Some("pub") || w(p+5)!=Some("let")
            || w(p+6)!=Some("int") || at(p+8)!=Some(&Tok::Assign)
            || !matches!(at(p+9),Some(Tok::Int(Some(_))))
            || at(p+10)!=Some(&Tok::Semi) || w(p+11)!=Some("end")
            || classes.len()>=16 || classes.insert(class,field).is_some() { return None; }
        p+=12;
    }
    if classes.is_empty() { return None; }
    let start=p;
    let name=identifier(p+1)?;
    let type_name=identifier(p+3)?;
    let lifetime=identifier(p+7)?;
    if w(p)!=Some("fnc") || at(p+2)!=Some(&Tok::Lt) || at(p+4)!=Some(&Tok::Comma)
        || !matches!(w(p+5),Some("lt"|"lifetime")) || at(p+6)!=Some(&Tok::Bang)
        || at(p+8)!=Some(&Tok::Gt) || at(p+9)!=Some(&Tok::LParen)
        || name=="main" || lifetime=="static" || classes.contains_key(name) || type_name==name {
        return None;
    }
    let bang=tokens.get(p+6)?.pos;
    let marker=tokens.get(p+5)?.pos;
    let id_pos=tokens.get(p+7)?.pos;
    if bang.line!=marker.line || bang.col!=marker.col+w(p+5)?.len() as u32
        || (id_pos.line==bang.line && id_pos.col<=bang.col+1) {return None;}
    let is_borrow=|j:usize| w(j)==Some("Borrow") && at(j+1)==Some(&Tok::Lt)
        && w(j+2)==Some(type_name) && at(j+3)==Some(&Tok::Comma)
        && w(j+4)==Some("lt") && at(j+5)==Some(&Tok::Assign)
        && w(j+6)==Some(lifetime) && at(j+7)==Some(&Tok::Gt);
    // Only literal-Boolean calls to the closed selector are supported. The
    // whole unit has no moving/rebinding owners and all roots remain live.
    // Both possible body origins must pass the same universal region bound.
    let selector=w(p+10)==Some("bool");
    if selector {
        let flag=identifier(p+11)?;
        let left=identifier(p+21)?;
        let right=identifier(p+31)?;
        if [flag,left,right].iter().any(|x|*x==name||*x==type_name)
            || flag==left||flag==right||left==right
            || at(p+12)!=Some(&Tok::Comma) || !is_borrow(p+13)
            || at(p+22)!=Some(&Tok::Comma) || !is_borrow(p+23)
            || at(p+32)!=Some(&Tok::RParen)
            || !matches!(at(p+33),Some(Tok::Colon|Tok::Arrow))
            || !is_borrow(p+34) || at(p+42)!=Some(&Tok::LBrace)
            || w(p+43)!=Some("if") || w(p+44)!=Some(flag)
            || at(p+45)!=Some(&Tok::LBrace) || w(p+46)!=Some("return")
            || w(p+47)!=Some(left) || at(p+48)!=Some(&Tok::Semi)
            || at(p+49)!=Some(&Tok::RBrace) || w(p+50)!=Some("return")
            || w(p+51)!=Some(right) || at(p+52)!=Some(&Tok::Semi)
            || at(p+53)!=Some(&Tok::RBrace) {return None;}
        p+=54;
    } else {
        let param=identifier(p+18)?;
        if !is_borrow(p+10) || at(p+19)!=Some(&Tok::RParen)
            || !matches!(at(p+20),Some(Tok::Colon|Tok::Arrow)) || !is_borrow(p+21)
            || at(p+29)!=Some(&Tok::LBrace) || w(p+30)!=Some("return")
            || w(p+31)!=Some(param) || at(p+32)!=Some(&Tok::Semi) || at(p+33)!=Some(&Tok::RBrace)
            || param==name || param==type_name {return None;}
        if explicit_lifetime_signature(tokens,p+3,p+8).code!="E_LIFETIME_GUEST_UNSUPPORTED" {return None;}
        p+=34;
    }
    if w(p)!=Some("pub") || w(p+1)!=Some("fnc") || w(p+2)!=Some("main")
        || at(p+3)!=Some(&Tok::LParen) || at(p+4)!=Some(&Tok::RParen)
        || !matches!(at(p+5),Some(Tok::Colon|Tok::Arrow)) || w(p+6)!=Some("int")
        || at(p+7)!=Some(&Tok::LBrace) { return None; }
    let mut out=tokens[..start].to_vec();
    out.extend_from_slice(&tokens[p..p+8]); p+=8;
    let mut owners=BTreeMap::<&str,&str>::new();
    let mut locals=BTreeSet::<&str>::new();
    let mut calls=0;
    loop {
        // Optional initialization writes before any loan exists; no later
        // mutation, shadowing, moves or observable side-effectful argument.
        if selector && calls==0 && at(p+1)==Some(&Tok::Dot) {
            let owner=w(p)?;
            let class=owners.get(owner)?;
            if w(p+2)!=classes.get(class).copied() || at(p+3)!=Some(&Tok::Assign)
                || !matches!(at(p+4),Some(Tok::Int(Some(_)))) || at(p+5)!=Some(&Tok::Semi) {return None;}
            out.extend_from_slice(&tokens[p..p+6]);p+=6;continue;
        }
        if w(p)!=Some("val") && !(selector && w(p)==Some("let") && w(p+3)==Some("new")){break;}
        let local=identifier(p+1)?;
        if local==name || classes.contains_key(local) || !locals.insert(local)
            || locals.len()>64 || at(p+2)!=Some(&Tok::Assign) { return None; }
        if w(p+3)==Some("new") {
            let class=w(p+4)?;
            if !classes.contains_key(class) || at(p+5)!=Some(&Tok::LParen)
                || at(p+6)!=Some(&Tok::RParen) || at(p+7)!=Some(&Tok::Semi) { return None; }
            owners.insert(local,class);
            out.extend_from_slice(&tokens[p..p+8]); p+=8;
        } else {
            if w(p+3)!=Some(name) || at(p+4)!=Some(&Tok::LParen) { return None; }
            use crate::lifetime_regions_v1::{instantiate_shared_return,InputLoanRegion,SharedReturnSignature};
            let (owner_at,semi)=if selector {
                let selected=match w(p+5)? {"true"=>0,"false"=>1,_=>return None};
                if at(p+6)!=Some(&Tok::Comma)||at(p+8)!=Some(&Tok::Comma)
                    ||at(p+10)!=Some(&Tok::RParen)||at(p+11)!=Some(&Tok::Semi){return None;}
                let a=owners.get(w(p+7)?)?;
                let b=owners.get(w(p+9)?)?;
                if a!=b{return None;}
                let sig=SharedReturnSignature{binders:1,input_binders:&[0,0],result_binder:0,result_origins:&[0,1],outlives:&[]};
                let proof=instantiate_shared_return(1,&sig,&[InputLoanRegion{required:1,allowed:1};2],1).ok()?;
                if proof.original_parameter_slots!=3{return None;}
                (p+7+2*selected,p+11)
            }else{
                if at(p+6)!=Some(&Tok::RParen)||at(p+7)!=Some(&Tok::Semi){return None;}
                owners.get(w(p+5)?)?;
                let sig=SharedReturnSignature{binders:1,input_binders:&[0],result_binder:0,result_origins:&[0],outlives:&[]};
                instantiate_shared_return(1,&sig,&[InputLoanRegion{required:1,allowed:1}],1).ok()?;
                (p+5,p+7)
            };
            out.extend_from_slice(&tokens[p..p+3]);
            let pos=tokens[p+3].pos;
            out.push(Token{tok:Tok::Ident("borrow".into()),pos});
            out.push(Token{tok:Tok::Bang,pos:Pos{line:pos.line,col:pos.col+6}});
            out.push(tokens[owner_at].clone());
            out.push(tokens[semi].clone());
            calls+=1;p=semi+1;
        }
    }
    if calls==0 || w(p)!=Some("return") { return None; }
    // No other executable expression, call, escape, mutation or nested scope.
    // The ordinary parser still checks the arithmetic grammar and field types.
    let mut j=p+1;
    while at(j)!=Some(&Tok::Semi) {
        match at(j)? {
            Tok::Int(Some(_))|Tok::Plus|Tok::Minus|Tok::Star|Tok::Slash|Tok::LParen|Tok::RParen => j+=1,
            Tok::Ident(id) if locals.contains(id.as_str()) && at(j+1)==Some(&Tok::Dot) => {
                let field=identifier(j+2)?;
                if !classes.values().any(|&x|x==field) {return None;}
                j+=3;
            },
            _=>return None,
        }
    }
    if at(j+1)!=Some(&Tok::RBrace)||at(j+2)!=Some(&Tok::Eof)||j+3!=tokens.len(){return None;}
    out.extend_from_slice(&tokens[p..]);
    Some(out)
}

pub fn lower(tokens: Vec<Token>) -> Result<Vec<Token>, Diagnostic> {
    if let Some(lowered)=lower_shared_identity_guest(&tokens){return Ok(lowered);}
    let mut templates = Vec::<Template>::new();
    let mut i = 0;
    let mut braces = 0usize;
    let mut nominal_blocks = 0usize;
    while i < tokens.len() {
        if word(&tokens[i]) == Some("define")
            && tokens
                .get(i + 1)
                .and_then(word)
                .is_some_and(|kind| matches!(kind, "class" | "actor" | "enum" | "module"))
        {
            nominal_blocks += 1;
        }
        if word(&tokens[i]) == Some("end") && braces == 0 && nominal_blocks > 0 {
            nominal_blocks -= 1;
        }
        if tokens[i].tok == Tok::LBrace {
            braces += 1;
        }
        if tokens[i].tok == Tok::RBrace {
            braces = braces.saturating_sub(1);
        }
        if let Some(template) = template_at(&tokens, i)? {
            if braces > 0 || nominal_blocks > 0 {
                return Err(error(
                    template.pos,
                    "E_UNSUPPORTED",
                    "generic methods or nested generic functions are not supported by the browser compiler",
                ));
            }
            if templates.len() == MAX_GENERIC_FUNCTIONS {
                return Err(error(template.pos, "E_SOURCE_LIMIT", "too many generic function templates"));
            }
            if templates.iter().any(|t| t.name == template.name) {
                return Err(error(template.pos, "E_DUPLICATE", "duplicate generic function template"));
            }
            i = template.end;
            templates.push(template);
        } else {
            i += 1;
        }
    }
    if templates.is_empty() {
        return Ok(tokens);
    }
    // The current scalar profile has no lexical resolution between methods,
    // actor scopes and source-local generic callables. Refuse mixed nominal
    // source rather than redirecting a method invocation into a free function.
    if tokens
        .windows(2)
        .any(|w| word(&w[0]) == Some("define") && matches!(word(&w[1]), Some("class" | "actor" | "state" | "module" | "enum")))
    {
        if let Some(diagnostic) = mixed_nominal_value_diagnostic(&tokens, &templates) {
            return Err(diagnostic);
        }
        return Err(error(
            templates[0].pos,
            "E_UNSUPPORTED",
            "scalar generics mixed with nominal declarations need scope-aware resolution",
        ));
    }
    let mut base = Vec::new();
    let mut begin = 0;
    for template in &templates {
        base.extend_from_slice(&tokens[begin..template.start]);
        begin = template.end;
    }
    base.extend_from_slice(&tokens[begin..]);
    // There is no safe overloading or shadowed callable resolution in the
    // bounded specializer. A same-named concrete callable or binding must
    // not have its references rewritten into a different generic function.
    for template in &templates {
        if base
            .windows(2)
            .any(|w| (word(&w[0]) == Some("fnc") || word(&w[0]) == Some("routine")) && word(&w[1]) == Some(template.name.as_str()))
            || base
                .windows(2)
                .any(|w| matches!(word(&w[0]), Some("val" | "let" | "const")) && word(&w[1]) == Some(template.name.as_str()))
        {
            return Err(error(
                template.pos,
                "E_DUPLICATE",
                "generic function name conflicts with a callable or local binding",
            ));
        }
    }
    let eof = base.pop().ok_or_else(|| error(Pos::default(), "E_SYNTAX", "empty source"))?;
    if eof.tok != Tok::Eof {
        return Err(error(eof.pos, "E_SYNTAX", "missing end-of-source"));
    }
    let mut out = Vec::new();
    let mut requested: BTreeMap<(usize, String), String> = BTreeMap::new();
    let mut at = 0;
    while at < base.len() {
        let tid = word(&base[at]).and_then(|name| templates.iter().position(|template| template.name == name));
        let Some(tid) = tid else {
            out.push(base[at].clone());
            at += 1;
            continue;
        };
        if at > 0 && matches!(base[at - 1].tok, Tok::Dot | Tok::ColonColon) {
            return Err(error(
                base[at].pos,
                "E_GENERIC_SCOPE",
                "generic function name cannot be rebound through member or namespace access",
            ));
        }
        let mut args_at = at + 1;
        let explicit = if base.get(args_at).map(|t| &t.tok) == Some(&Tok::Lt) {
            let chosen = base.get(args_at + 1).and_then(scalar).ok_or_else(|| {
                error(
                    base[at].pos,
                    "E_UNSUPPORTED_TYPE",
                    "generic type argument must be an admitted scalar",
                )
            })?;
            if base.get(args_at + 2).map(|t| &t.tok) != Some(&Tok::Gt) {
                return Err(error(base[at].pos, "E_UNSUPPORTED", "generic call needs one type argument"));
            }
            args_at += 3;
            Some(chosen)
        } else {
            None
        };
        if base.get(args_at).map(|t| &t.tok) != Some(&Tok::LParen) {
            return Err(error(base[at].pos, "E_INFER", "generic callable cannot escape as a value"));
        }
        let end = pair(&base, args_at, Tok::LParen, Tok::RParen).ok_or_else(|| error(base[at].pos, "E_SYNTAX", "unclosed generic call"))?;
        // The first compiler profile must not silently leave nested generic
        // calls in rewritten arguments, which could change overload meaning.
        if base[args_at + 1..end]
            .iter()
            .any(|token| word(token).is_some_and(|name| templates.iter().any(|candidate| candidate.name == name)))
        {
            return Err(error(
                base[at].pos,
                "E_UNSUPPORTED",
                "nested generic calls require a scope-aware type solver",
            ));
        }
        let inferred = context(&base, at, end);
        if explicit.is_some() && inferred.is_some() && explicit != inferred {
            return Err(error(
                base[at].pos,
                "E_TYPE",
                "explicit type argument conflicts with expected result",
            ));
        }
        let to = explicit.or(inferred).ok_or_else(|| {
            error(
                base[at].pos,
                "E_INFER",
                "unknown generic result type: use <Type>, : Type, as Type or typed binding",
            )
        })?;
        let key = (tid, to.to_string());
        if !requested.contains_key(&key) {
            if requested.len() == MAX_INSTANCES {
                return Err(error(base[at].pos, "E_SOURCE_LIMIT", "too many generic instances"));
            }
            let generated = format!("__atto_generic_{tid}_{to}");
            if tokens.iter().any(|t| word(t) == Some(generated.as_str())) {
                return Err(error(base[at].pos, "E_DUPLICATE", "generated generic name collides with source"));
            }
            requested.insert(key.clone(), generated);
        }
        let generated = requested.get(&key).expect("specialization inserted");
        out.push(Token {
            tok: Tok::Ident(generated.clone()),
            pos: base[at].pos,
        });
        out.extend_from_slice(&base[args_at..=end]);
        at = end + 1;
    }
    if templates
        .iter()
        .enumerate()
        .any(|(tid, _)| !requested.keys().any(|key| key.0 == tid))
    {
        return Err(error(
            templates[0].pos,
            "E_UNSUPPORTED",
            "uninstantiated generic definition cannot be type-checked in this browser profile",
        ));
    }
    for ((tid, to), generated) in &requested {
        out.extend(specialize(&templates[*tid], to, generated)?);
    }
    out.push(eof);
    if out.len() > MAX_TOKENS {
        return Err(error(Pos::default(), "E_SOURCE_LIMIT", "expanded generics exceed token budget"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    const GENERIC: &str = "fnc calculate<T>(int x): T { return (x + 3) as T; }";

    #[test]
    fn scalar_specialization_rewrites_both_template_and_call() {
        let src = format!("{GENERIC} pub fnc main(): int {{ val y = calculate(5) as float; return 0; }}");
        let lowered = lower(lex(&src).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.iter().filter(|w| **w == "__atto_generic_0_float").count() >= 2);
        assert!(!words.iter().any(|w| *w == "calculate"));
        assert!(!words.iter().any(|w| *w == "T"));
        assert_eq!(lowered.last().map(|t| &t.tok), Some(&Tok::Eof));
    }

    #[test]
    fn distinct_types_create_distinct_instances() {
        let src = format!("{GENERIC} pub fnc main(): int {{ val x = calculate<int>(5); val y = calculate(5) : float; return x; }}");
        let lowered = lower(lex(&src).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.contains(&"__atto_generic_0_int"));
        assert!(words.contains(&"__atto_generic_0_float"));
    }

    #[test]
    fn no_generic_source_keeps_identical_tokens() {
        let src = "pub fnc main(): int { return 42; }";
        let lexed = lex(src).unwrap();
        let lowered = lower(lexed.clone()).unwrap();
        assert_eq!(
            lowered.iter().map(|t| &t.tok).collect::<Vec<_>>(),
            lexed.iter().map(|t| &t.tok).collect::<Vec<_>>()
        );
    }

    #[test]
    fn ambiguous_and_shadowed_instances_are_rejected() {
        for (src, code) in [
            (
                format!("{GENERIC} pub fnc main(): int {{ val x = calculate(5); return 0; }}"),
                "E_INFER",
            ),
            (
                format!("{GENERIC} pub fnc main(): int {{ val x = calculate<int>(5) as float; return 0; }}"),
                "E_TYPE",
            ),
            (
                format!("{GENERIC} pub fnc main(): int {{ val calculate = 9; return 0; }}"),
                "E_DUPLICATE",
            ),
        ] {
            assert_eq!(lower(lex(&src).unwrap()).unwrap_err().code, code);
        }
    }

    #[test]
    fn template_type_variable_does_not_rewrite_runtime_bindings_or_values() {
        for source in [
            "fnc calculate<T>(int x): T { val T = 5; return x as T; } pub fnc main(): int { return calculate<int>(5); }",
            "fnc calculate<T>(int x): T { return T; } pub fnc main(): int { return calculate<int>(5); }",
            "fnc calculate<T>(int x): T { return x.T as T; } pub fnc main(): int { return calculate<int>(5); }",
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE", "{source}");
        }
    }

    #[test]
    fn member_and_nested_generic_invocations_are_explicitly_rejected() {
        for (source, expected) in [
            (
                "fnc calculate<T>(int x): T { return x as T; } pub fnc main(): int { return obj.calculate<int>(5); }",
                "E_GENERIC_SCOPE",
            ),
            (
                "fnc calculate<T>(int x): T { return x as T; } pub fnc main(): int { return calculate<int>(calculate<int>(5)); }",
                "E_UNSUPPORTED",
            ),
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, expected, "{source}");
        }
    }

    #[test]
    fn type_first_formal_parameter_can_use_the_generic_type_variable() {
        let source = "fnc identity<T>(T x): T { return x; } pub fnc main(): int { return identity<int>(5); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.contains(&"__atto_generic_0_int"));
        assert!(!words.contains(&"T"));
    }

    #[test]
    fn ternary_value_arm_is_not_a_generic_type_position() {
        for body in [
            "return true ? 1 : T;",
            "return (true ? 1 : T);",
            "return true ? (1 + 2) : T;",
            "return true ? 1 : (false ? 2 : T);",
        ] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE", "{source}");
        }
    }

    #[test]
    fn ordinary_generic_type_positions_survive_ternary_guard() {
        for body in ["return (true ? 1 : 2) as T;", "return (true ? 1 : 2) : T;", "val x: T = 1; return x;"] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            let lowered = lower(lex(&source).unwrap()).unwrap();
            assert!(lowered.iter().all(|t| word(t) != Some("T")));
            assert!(lowered.iter().any(|t| word(t) == Some("__atto_generic_0_int")));
        }
    }

    #[test]
    fn nested_generic_method_never_becomes_an_unchecked_free_function() {
        let src = "define class C as pub fnc calculate<T>(int x): T { return x as T; } end pub fnc main(): int { return 0; }";
        assert_eq!(lower(lex(src).unwrap()).unwrap_err().code, "E_UNSUPPORTED");
    }
    #[test]
    fn mixed_nominal_generic_argument_uses_ordinary_value_lookup() {
        let source = include_str!("../tests/fixtures/fail/1000-class-type-as-generic-value.atto");
        let tokens = lex(source).unwrap();
        let argument = tokens.iter().rev().find(|t| word(t) == Some("Parcel")).unwrap().pos;
        let rejected = lower(tokens).unwrap_err();
        assert_eq!(rejected.code, "E_TYPE_NOT_VALUE");
        assert_eq!(rejected.pos, argument);
        let rejected = crate::compile(source).unwrap_err();
        assert_eq!(rejected.code, "E_TYPE_NOT_VALUE");
        assert_eq!(rejected.pos, argument);
    }

    #[test]
    fn diagnostic_projection_never_admits_mixed_nominal_programs() {
        for source in [
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val int Parcel = 42; return identity(Parcel); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity<int>(42); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity(42); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return other.identity(Parcel); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val identity = 1; return identity(Parcel); }",
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_UNSUPPORTED", "{source}");
        }
    }

}

#[cfg(test)]
mod shared_selector_guest_tests {
    const DECL:&str="define class C as pub let int value = 21; end define class D as pub let int value = 22; end fnc choose<T, lt! a>(bool first, Borrow<T, lt=a> x, Borrow<T, lt=a> y): Borrow<T, lt=a> { if first { return x; } return y; }";
    fn source(body:&str)->String{format!("{DECL} pub fnc main(): int {{ {body} }}")}
    #[test]
    fn literal_selector_both_origins_and_census() {
        let src=source("val x = new C(); let y = new C(); y.value = 22; val a = choose(true, x, y); val b = choose(false, x, y); return 2 * a.value + b.value - 22;");
        let (bytes,loans)=crate::compile_with_loan_binding_census(&src).unwrap();
        assert_eq!(bytes,crate::compile(&src).unwrap());
        assert_eq!(loans.len(),2);
        assert_ne!(loans[0].owner,loans[1].owner);
        assert!(loans.iter().all(|l|l.kind==crate::loan_binding_census::Kind::SharedClass&&l.end.is_some()));
        let same=source("val x = new C(); val a = choose(false, x, x); return a.value + x.value;");
        assert!(crate::compile(&same).is_ok());
    }
    #[test]
    fn dynamic_or_unproved_selector_fails_closed() {
        for body in [
            "val x = new C(); val y = new D(); val a = choose(true, x, y); return a.value;",
            "val x = new C(); val y = new C(); val a = choose(x.value == 21, x, y); return a.value;",
            "val x = new C(); let y = new C(); val a = choose(true, x, y); y.value = 22; return a.value;",
            "val x = new C(); val y = new C(); val a = choose(true, x, y); val b = choose(false, x, a); return b.value;",
            "val x = new C(); val y = new C(); val a = choose(true, x, y); return a;",
        ] {assert!(crate::compile(&source(body)).is_err(),"{body}");}
        let good=source("val x = new C(); val y = new C(); val a = choose(true, x, y); return a.value;");
        assert!(crate::compile(&good.replace("if first { return x; }","if first { return y; }")).is_err());
    }
}
