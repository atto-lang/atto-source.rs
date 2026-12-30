//! Closed initial compiler profile: local readonly ordinary class loans.
//! Checked AST elaboration, never a host evaluation or fallback.
use crate::ast::*;
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;

fn deny(pos: Pos, message: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_LOCAL_LOAN_PROFILE", message)
}
fn conflict(pos: Pos, message: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_BORROW", message)
}
fn scalar(t: Type) -> bool { matches!(t, Type::Int | Type::Bool) }

#[derive(Clone)]
enum Local {
    Scalar,
    Object { class: String, root: String, loan: bool },
}
struct Profile {
    classes: BTreeSet<String>,
    names: Vec<(String, Pos)>,
    fuel: usize,
}

pub(crate) fn elaborate(tokens: Vec<Token>) -> R<Program> {
    if tokens.len() > 4096 {
        return Err(deny(Pos::default(), "token budget"));
    }
    // The legacy parser erases const-mut referent syntax. Until that
    // representation is available, reject rather than reinterpret it.
    for pair in tokens.windows(2) {
        if matches!((&pair[0].tok, &pair[1].tok),
            (Tok::Ident(a), Tok::Ident(b)) if a == "const" && b == "mut") {
            return Err(deny(pair[0].pos, "const mut class qualifier requires independent referent permissions"));
        }
    }
    // No imports, target declarations, alternate lowerers or source globals
    // can enter this standalone parsed, checked, bounded profile.
    let mut program = crate::parser::Parser::for_implicit_local_loan_profile(tokens).parse_program()?;
    if !program.contracts.is_empty() || !program.actors.is_empty() || !program.enums.is_empty()
        || program.actor_interface.is_some() || !program.array_types.is_empty() {
        return Err(deny(Pos::default(), "ordinary closed class/scalar program required"));
    }
    let mut p = Profile { classes: BTreeSet::new(), names: program.type_names.clone(), fuel: 4096 };
    for class in &program.classes {
        if !class.bases.is_empty() || !class.implements.is_empty()
            || class.state_container || class.ctor.is_some() || !class.methods.is_empty()
            || class.fields.is_empty() || !p.classes.insert(class.name.clone()) {
            return Err(deny(class.pos, "literal scalar-field ordinary class required"));
        }
        for field in &class.fields {
            if !scalar(field.ty) || !matches!(field.init.as_ref().map(|v| &v.kind),
                Some(ExprKind::Int(Some(_)) | ExprKind::Bool(_))) {
                return Err(deny(field.pos, "literal scalar field required"));
            }
        }
    }
    for f in &mut program.funcs {
        if f.is_generator || f.is_suspending || f.is_pure || f.declared_effects.is_some()
            || !f.params.is_empty() {
            return Err(deny(f.pos, "sequential parameterless function required"));
        }
        p.block(&mut f.body, &BTreeMap::new(), 0)?;
    }
    Ok(program)
}
impl Profile {
    fn tick(&mut self, pos: Pos, depth: usize) -> R<()> {
        if depth > 48 || self.fuel == 0 { return Err(deny(pos, "AST budget")); }
        self.fuel -= 1;
        Ok(())
    }
    fn class_annotation(&self, ty: Option<Type>, class: &str, pos: Pos) -> R<()> {
        if let Some(t) = ty {
            if !matches!(t, Type::Named(i) if self.names.get(i as usize).is_some_and(|v| v.0 == class)) {
                return Err(deny(pos, "nominal loan annotation mismatch"));
            }
        }
        Ok(())
    }
    fn loan_live(locals: &BTreeMap<String, Local>, root: &str) -> bool {
        locals.values().any(|l| matches!(l, Local::Object {root:r,loan:true,..} if r == root))
    }
    fn block(&mut self, stmts: &mut [Stmt], outer: &BTreeMap<String, Local>, depth: usize) -> R<()> {
        let mut locals = outer.clone();
        for stmt in stmts {
            self.tick(Pos::default(), depth)?;
            match stmt {
                Stmt::Bind {kind,name,ty,init,pos} => {
                    if locals.contains_key(name) { return Err(deny(*pos, "shadowing unsupported")); }
                    let local = match &init.kind {
                        ExprKind::New(class,args) if args.is_empty() && self.classes.contains(class) => {
                            self.class_annotation(*ty,class,*pos)?;
                            Local::Object{class:class.clone(),root:name.clone(),loan:false}
                        }
                        ExprKind::Var(source) if matches!(locals.get(source),Some(Local::Object{..})) => {
                            let Local::Object{class,root,..} = locals.get(source).unwrap() else { unreachable!() };
                            if *kind != BindKind::Const {
                                return Err(conflict(*pos,"implicit shared loan cannot acquire mutable or rebindable authority"));
                            }
                            self.class_annotation(*ty,class,*pos)?;
                            let class=class.clone(); let root=root.clone();
                            // A checked lexical reborrow of a fixed shared
                            // local has exactly the same allocation root.
                            // No general runtime parent-loan handle is emitted.
                            init.kind=ExprKind::Ownership(OwnershipOp::Borrow,false,
                                Box::new(Expr{kind:ExprKind::Var(root.clone()),pos:init.pos}));
                            Local::Object{class,root,loan:true}
                        }
                        ExprKind::Ownership(op @ (OwnershipOp::Borrow | OwnershipOp::Take),false,inner) => {
                            let ExprKind::Var(source)=&inner.kind else { return Err(deny(*pos,"named local operation required")); };
                            let Some(Local::Object{class,root,loan})=locals.get(source) else {return Err(deny(*pos,"class local operation required"));};
                            self.class_annotation(*ty,class,*pos)?;
                            if *op==OwnershipOp::Take {
                                if *loan || Self::loan_live(&locals,root) {
                                    return Err(conflict(*pos,"take requires owned data; cannot move borrowed alias or owner while borrowed"));
                                }
                                Local::Object{class:class.clone(),root:name.clone(),loan:false}
                            } else {
                                if *kind==BindKind::Let {return Err(conflict(*pos,"shared loan cannot be rebindable"));}
                                let class=class.clone();let root=root.clone();
                                init.kind=ExprKind::Ownership(OwnershipOp::Borrow,false,
                                    Box::new(Expr{kind:ExprKind::Var(root.clone()),pos:init.pos}));
                                Local::Object{class,root,loan:true}
                            }
                        }
                        _ => {
                            if ty.is_some_and(|t|!scalar(t)){return Err(deny(*pos,"scalar initializer required"));}
                            self.expression(init,&locals,depth+1)?;
                            Local::Scalar
                        }
                    };
                    locals.insert(name.clone(),local);
                }
                Stmt::Block(body) => self.block(body,&locals,depth+1)?,
                Stmt::Return(Some(value),pos) => {
                    if let ExprKind::Var(name)=&value.kind {
                        if let Some(Local::Object{root,loan,..})=locals.get(name) {
                            if *loan { return Err(Diagnostic::new(*pos,"E_LIFETIME","borrowed local cannot escape owner through return")); }
                            if Self::loan_live(&locals,root){return Err(conflict(*pos,"cannot return owner while lexically borrowed"));}
                            continue;
                        }
                    }
                    self.expression(value,&locals,depth+1)?;
                }
                Stmt::Assign{name,value,pos} => {
                    if !matches!(locals.get(name),Some(Local::Scalar)){return Err(deny(*pos,"scalar assignment required"));}
                    self.expression(value,&locals,depth+1)?;
                }
                Stmt::FieldAssign{target,value,pos,..} => {
                    let ExprKind::Var(name)=&target.kind else {return Err(deny(*pos,"named field owner required"));};
                    let Some(Local::Object{root,loan,..})=locals.get(name) else {return Err(deny(*pos,"class field owner required"));};
                    if *loan {return Err(conflict(*pos,"shared borrow cannot mutate a field"));}
                    if Self::loan_live(&locals,root){return Err(conflict(*pos,"cannot mutate owner while borrowed"));}
                    self.expression(value,&locals,depth+1)?;
                }
                _ => return Err(deny(Pos::default(),"unsupported statement")),
            }
        }
        Ok(())
    }
    fn expression(&mut self,e:&Expr,locals:&BTreeMap<String,Local>,depth:usize)->R<()>{
        self.tick(e.pos,depth)?;
        match &e.kind{
            ExprKind::Int(Some(_))|ExprKind::Bool(_)=>Ok(()),
            ExprKind::Var(n) if matches!(locals.get(n),Some(Local::Scalar))=>Ok(()),
            ExprKind::Member(base,_) if matches!(&base.kind,ExprKind::Var(n) if matches!(locals.get(n),Some(Local::Object{..})))=>Ok(()),
            ExprKind::Binary(_,a,b)=>{self.expression(a,locals,depth+1)?;self.expression(b,locals,depth+1)},
            _=>Err(deny(e.pos,"unsupported expression")),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn local_only_profile_excludes_contracts_and_inherited_layouts() {
        for decl in [
            "define interface Face as read(): int; end",
            "define class C extends Parent as pub let int n = 1; end",
            "define class C implements Face as pub let int n = 1; end",
        ] {
            let source = format!("{decl} pub fnc main(): int {{ return 1; }}");
            let error = crate::compile_implicit_local_loans_v1(&source).unwrap_err();
            assert_eq!(error.code, "E_LOCAL_LOAN_PROFILE", "{decl}: {error}");
        }
    }
}
