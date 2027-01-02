//! Interface methods that wait: `susp read(): int;` in an interface.
//!
//! Waiting is part of the contract, so a class declares the method with `susp`
//! exactly when the interface does. A call is awaited where it is made. With
//! one class it is a call of that class's method. With several, the schema of
//! the object chooses, as it does for a call that was kept (`nominal_held`).
use super::*;

pub(super) const CHANGING_LOAN: &str =
    "E_LOAN_SUSPEND: exclusive call loan cannot cross suspension";

pub(super) fn differs(class: &str, method: &str, interface_waits: bool) -> String {
    if interface_waits {
        format!("E_INTERFACE: {class}.{method} has to be declared with susp, as in its interface")
    } else {
        format!("E_INTERFACE: {class}.{method} suspends, but its interface does not say so")
    }
}

fn suspends(value: &Value) -> bool {
    match value {
        Value::Await(..)
        | Value::TrapAwait(..)
        | Value::CliStaticSelect(..)
        | Value::CliMixedSelect(..) => true,
        Value::TrapCall(_, _, value) | Value::TrapFlat(_, value) => suspends(value),
        _ => false,
    }
}

impl Checker<'_> {
    /// Whether `method` may be called here with `args`.
    pub(super) fn may_wait(
        &self,
        method: &str,
        contract: &InterfaceMethod,
        args: &[Expr],
        immediately_awaited: bool,
    ) -> Result<(), String> {
        if !immediately_awaited {
            return Err(error(format!(
                "E_HELD_CALL: {method} suspends and is called through an interface; \
                 write `await` before the call"
            )));
        }
        if self.state_guard.is_some() {
            return Err(error("suspending helper in state guard"));
        }
        if !self.can_suspend() {
            return Err(error("suspending call requires suspendable owner"));
        }
        let changes = |(formal, arg): (&Formal, &Expr)| {
            formal.ty.owner() && formal.loan_for(arg) == Loan::BorrowMut
        };
        if contract.receiver_mut || contract.params.iter().zip(args).any(changes) {
            return Err(error(CHANGING_LOAN));
        }
        if args.iter().any(|arg| matches!(arg, Expr::NamedArg(..))) {
            return Err(error(
                "named arguments require an ordinary synchronous call",
            ));
        }
        function::stays_here(contract.result)
    }
    /// The call of an interface method that waits, for the `await` around it.
    pub(super) fn waiting_call(
        &mut self,
        result: Ty,
        receiver: TypedValue,
        (params, arguments): (&[Formal], Vec<Value>),
        targets: &[(usize, usize)],
    ) -> Result<TypedValue, String> {
        let Ty::Future(id) = self.declarations.future_type(result) else {
            unreachable!()
        };
        self.uses_cli = true;
        if let [(_, function)] = targets {
            let all = std::iter::once(receiver.value).chain(arguments).collect();
            let call = Value::SuspCall(*function, all);
            return Ok(TypedValue::owned(Ty::CallFuture(id), call));
        }
        self.uses_dispatch = true;
        if arguments.iter().any(suspends) {
            return Err(error(
                "E_CLI_ARGUMENT_CONTINUATION: bind the suspending argument to a local first",
            ));
        }
        // Each class has its own frame, so the values wait in locals until the
        // class is known.
        let mut keep = |ty: Ty| {
            if self.locals >= MAX_LOCALS {
                return Err(error("interface call local limit"));
            }
            self.locals += 1;
            self.local_types.push(ty);
            Ok(self.locals - 1)
        };
        let object = keep(receiver.ty)?;
        let found = keep(receiver.ty)?;
        let mut code = vec![Instruction::Let(object, receiver.value)];
        let mut all = vec![Value::Local(found)];
        for (formal, argument) in params.iter().zip(arguments) {
            let local = keep(formal.ty)?;
            code.push(Instruction::Let(local, argument));
            all.push(Value::Local(local));
        }
        let calls = targets
            .iter()
            .map(|(class, function)| (*class as i64 + 1, *function, all.clone()))
            .collect();
        let from = Value::Block(code, Box::new(Value::Local(object)));
        let call = Value::HeldAwait(Box::new(from), found, calls);
        Ok(TypedValue::owned(Ty::CallFuture(id), call))
    }

    pub(super) fn declares_function(&self, name: &str, arguments: usize) -> bool {
        let key = (self.signature.unit, name.to_owned(), arguments);
        self.declarations.function_names.contains_key(&key)
            || self.declarations.generic_borrows.contains_key(&key)
    }

    /// `sleep(...)` outside an actor, which is `process.sleep_async(milliseconds)`.
    pub(super) fn plain_sleep(
        &mut self,
        scope: &mut Scope,
        milliseconds: Expr,
    ) -> Result<TypedValue, String> {
        if !self.can_suspend() || self.state_guard.is_some() {
            return Err(error(
                "sleep requires a function that can suspend, outside critical state",
            ));
        }
        let sleep = Expr::Member(Box::new(Expr::Name("process".into())), "sleep_async".into());
        self.expression(scope, &Expr::Call(Box::new(sleep), vec![milliseconds]))
    }
}
