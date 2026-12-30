//! Strict forward-port of the scalar replacement portion of #146.
//! No first-class value or heap ABI is introduced. Each admitted factory is
//! fully described by its immutable int arguments and pure scalar callback.
//! Unlike the historical branch, current main has no general heap-backed
//! factory lowering, so this admission must validate the complete source
//! shape before replacing it. Every executable argument and the whole
//! callback body then undergo ordinary typed checking.
use crate::ast::*;
use crate::diag::Pos;
use super::callable_ir::CallableSignature;
use std::collections::BTreeSet;
const MAX_DEPTH:usize=96;
const MAX_CAPTURES:usize=16;
fn expr(kind:ExprKind,pos:Pos)->Expr {Expr{kind,pos}}
fn identifier(s:&str)->bool {
    let mut b=s.bytes();
    b.next().is_some_and(|x|x.is_ascii_alphabetic()||x==b'_') &&
        b.all(|x|x.is_ascii_alphanumeric()||x==b'_') &&
        s!="_" && !super::reserved_top_level_function_name(s) &&
        !matches!(s,"ActorRef"|"ActorMail"|"int"|"bool"|"boolean")
}
fn collect(e:&Expr,arg:&str,params:&[Param],used:&mut BTreeSet<String>,depth:usize)->Option<()> {
    if depth>=MAX_DEPTH{return None;}
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Bool(_)=>{},
        ExprKind::Var(n) if n==arg=>{},
        ExprKind::Var(n)=>{if !params.iter().any(|p|p.name==*n){return None;}used.insert(n.clone());},
        ExprKind::Unary(_,x)=>collect(x,arg,params,used,depth+1)?,
        ExprKind::Binary(_,a,b)=>{collect(a,arg,params,used,depth+1)?;collect(b,arg,params,used,depth+1)?;},
        ExprKind::Ternary(c,a,b) | ExprKind::LogicalJoin(c,a,b)=>{collect(c,arg,params,used,depth+1)?;collect(a,arg,params,used,depth+1)?;collect(b,arg,params,used,depth+1)?;},
        _=>return None,
    }
    Some(())
}
pub(super) fn inline_scalar_returns(source: &Program) -> Option<Program> {
    use std::collections::BTreeMap;
    // Single fresh source invocation only: no guest-visible heap identity,
    // allocation observation, factory address, nominal state or effects.
    if source.funcs.len() != 2 || !source.classes.is_empty() ||
        !source.actors.is_empty() || !source.enums.is_empty() || !source.array_types.is_empty() ||
        source.actor_interface.is_some() { return None; }
    let factory = source.funcs.iter().find(|f| matches!(f.ret, Type::Callable(_)))?;
    let main = source.funcs.iter().find(|f| f.name == "main")?;
    if factory.name == "main" || !identifier(&factory.name) || factory.is_generator || main.is_generator ||
        factory.is_suspending || main.is_suspending || factory.declared_effects.is_some() || main.declared_effects.is_some() ||
        main.ret != Type::Int || !main.params.is_empty() ||
        factory.params.is_empty() || factory.params.len() > MAX_CAPTURES ||
        factory.params.iter().any(|p| p.mutable || p.ty != Type::Int || !identifier(&p.name) || p.omittable || p.none_default.is_some() || p.omission_default.is_some()) ||
        main.body.len() < 2 || main.body.len() > 9 { return None; }
    let signature=CallableSignature::from_source_type(factory.ret,&source.type_names,factory.pos).ok()?;
    if signature.params != [Type::Int] || signature.result != Type::Int ||
        factory.params.iter().map(|p| &p.name).collect::<BTreeSet<_>>().len()!=factory.params.len(){return None;}
    let [Stmt::Return(Some(value), _)] = factory.body.as_slice() else { return None; };
    let ExprKind::Lambda { params, parameter_types, return_type, body: LambdaBody::Expression(body) } = &value.kind
        else { return None; };
    let [arg] = params.as_slice() else { return None; };
    if !identifier(arg) || parameter_types.len()!=1 ||
        parameter_types[0].as_deref().is_some_and(|t|t!="int") ||
        return_type.as_deref().is_some_and(|t|t!="int") { return None; }
    let mut used = BTreeSet::new();
    collect(body, arg, &factory.params, &mut used, 0)?;
    if used.is_empty() { return None; }
    let captured: Vec<usize> = factory.params.iter().enumerate()
        .filter_map(|(i,p)| used.contains(&p.name).then_some(i)).collect();
    let helper = "$atto_inline_return_call";
    // The only admitted factory arguments are closed pure scalar expressions.
    // Every argument, even an unused one, gets evaluated once in source order.
    fn closed(e: &Expr, depth: usize) -> bool {
        if depth >= MAX_DEPTH { return false; }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => true,
            ExprKind::Unary(_, a) => closed(a, depth + 1),
            ExprKind::Binary(_, a, b) => closed(a, depth + 1) && closed(b, depth + 1),
            ExprKind::Ternary(c,a,b) | ExprKind::LogicalJoin(c,a,b) => closed(c, depth + 1) && closed(a, depth + 1) && closed(b, depth + 1),
            _ => false,
        }
    }
    fn rewrite(e: &Expr, env: &BTreeMap<String, Vec<String>>, helper: &str,
               depth: usize) -> Option<Expr> {
        if depth >= MAX_DEPTH { return None; }
        let pos = e.pos;
        let kind = match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => e.kind.clone(),
            ExprKind::Unary(op, a) => ExprKind::Unary(*op, Box::new(rewrite(a,env,helper,depth+1)?)),
            ExprKind::Binary(op,a,b) => ExprKind::Binary(*op,
                Box::new(rewrite(a,env,helper,depth+1)?),Box::new(rewrite(b,env,helper,depth+1)?)),
            ExprKind::Ternary(c,a,b) => ExprKind::Ternary(Box::new(rewrite(c,env,helper,depth+1)?),
                Box::new(rewrite(a,env,helper,depth+1)?),Box::new(rewrite(b,env,helper,depth+1)?)),
            ExprKind::LogicalJoin(c,a,b) => ExprKind::LogicalJoin(Box::new(rewrite(c,env,helper,depth+1)?),
                Box::new(rewrite(a,env,helper,depth+1)?),Box::new(rewrite(b,env,helper,depth+1)?)),
            ExprKind::Call(name,args) => {
                let captures = env.get(name)?;
                let [actual] = args.as_slice() else { return None; };
                let mut lowered: Vec<Expr> = captures.iter().map(|n| expr(ExprKind::Var(n.clone()),pos)).collect();
                lowered.push(rewrite(actual,env,helper,depth+1)?);
                ExprKind::Call(helper.to_owned(),lowered)
            }
            _ => return None,
        };
        Some(expr(kind,pos))
    }
    let mut env = BTreeMap::new();
    let mut statements = Vec::new();
    let (last, bindings) = main.body.split_last()?;
    for (slot, stmt) in bindings.iter().enumerate() {
        let Stmt::Bind { kind: BindKind::Val, name, ty: None, init, pos } = stmt else { return None; };
        if !identifier(name) || name == &factory.name || name == "main" || env.contains_key(name) { return None; }
        let ExprKind::Call(target,args) = &init.kind else { return None; };
        if target != &factory.name || args.len() != factory.params.len() ||
            !args.iter().all(|a| closed(a,0)) { return None; }
        let names: Vec<String> = (0..args.len()).map(|i| format!("$atto_inline_return_{slot}_{i}")).collect();
        for (name, init) in names.iter().zip(args) {
            statements.push(Stmt::Bind { kind: BindKind::Val, name: name.clone(),
                ty: Some(Type::Int), init: init.clone(), pos: *pos });
        }
        env.insert(name.clone(), captured.iter().map(|&i| names[i].clone()).collect());
    }
    let Stmt::Return(Some(ret),pos) = last else { return None; };
    statements.push(Stmt::Return(Some(rewrite(ret,&env,helper,0)?),*pos));
    let mut helper_params: Vec<Param> = captured.iter().map(|&i| factory.params[i].clone()).collect();
    helper_params.push(Param { name:arg.clone(), ty:Type::Int, mutable:false,pos:value.pos,omittable:false,none_default:None,omission_default:None });
    let mut main = main.clone();
    main.body = statements;
    let helper_func = Func {name:helper.to_owned(),pos:value.pos,is_generator:false,is_suspending:false,is_pure:true,declared_effects:None,
        params:helper_params,ret:Type::Int,body:vec![Stmt::Return(Some(body.as_ref().clone()),value.pos)]};
    let mut result=source.clone();
    result.funcs=vec![main,helper_func];
    Some(result)
}
