//! Diagnose a proved actor-local loan escape before reporting that the
//! backend cannot encode class mail. This check never admits a payload.
use super::*;

/// Only track direct, straight-line bindings. Stop at control flow,
/// reassignment or shadowing rather than guessing which definition is live.
pub(super) fn reject(p: &Program, actor: &str, payload: &str) -> R<()> {
    #[derive(Clone, Copy, PartialEq)]
    enum Origin {
        Owner,
        Loan,
        Receiver,
        Other,
    }
    for function in &p.funcs {
        let mut roots = BTreeMap::new();
        for stmt in &function.body {
            match stmt {
                Stmt::Bind { name, init, .. } => {
                    if roots.contains_key(name) {
                        break;
                    }
                    let origin = match &init.kind {
                        ExprKind::New(class, args) if class == payload && args.is_empty() => Origin::Owner,
                        ExprKind::Spawn(spawn) if spawn.actor == actor => Origin::Receiver,
                        ExprKind::Ownership(OwnershipOp::Borrow, _, value) => match &value.kind {
                            ExprKind::Var(root) if roots.get(root) == Some(&Origin::Owner) => Origin::Loan,
                            _ => Origin::Other,
                        },
                        ExprKind::Int(_) | ExprKind::Bool(_) => Origin::Other,
                        _ => break,
                    };
                    roots.insert(name.clone(), origin);
                }
                Stmt::Expr(Expr {
                    kind: ExprKind::MethodCall(receiver, method, args),
                    ..
                }) if method == "send" && args.len() == 1 => {
                    let ExprKind::Var(target) = &receiver.kind else { break };
                    if roots.get(target) != Some(&Origin::Receiver) {
                        break;
                    }
                    let arg = &args[0];
                    if matches!(&arg.kind,ExprKind::Var(id) if roots.get(id)==Some(&Origin::Loan)) {
                        return Err(Diagnostic::new(
                            arg.pos,
                            "E_ACTOR_LOAN_ESCAPE",
                            "a caller-local loan cannot escape through an actor mailbox",
                        ));
                    }
                    break;
                }
                _ => break,
            }
        }
    }
    Ok(())
}
