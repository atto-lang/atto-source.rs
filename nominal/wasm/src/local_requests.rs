//! Local serial request actors. A synchronous turn finishes before the caller
//! resumes. The returned future owns a distinct receipt, so awaiting in a
//! different order cannot read another request's response.
use super::{CliOp, Lower, Value, function_name, unsupported};
use atto_nominal_source::{ActorSignature, MAIL_SCHEMA, REQUEST_ERROR_SCHEMA, SEND_ERROR_SCHEMA, SupervisorSelection};

pub(super) fn supported(actor: &ActorSignature) -> bool {
    if let Some(mail) = &actor.mail {
        return actor.serial
            && !actor.isolated
            && actor.fields.is_empty()
            && actor.retire.is_none()
            && mail.messages.len() == 1
            && mail.init_types.is_empty();
    }
    actor.generic.as_ref().is_some_and(|contract| contract.protocols.len() == 1)
        && !actor.isolated
        && actor.serial
        && actor.fields.is_empty()
        && actor.init.is_none()
        && actor.retire.is_none()
}

impl Lower<'_, '_> {
    pub(super) fn local_request(&mut self, op: &CliOp, args: &[Value]) -> Result<(), String> {
        let program = self.output.program;
        let actors = || program.actors.iter().filter(|actor| actor.generic.is_some());
        let mail = |index: usize| {
            program
                .actors
                .iter()
                .filter(|actor| actor.mail.is_some())
                .nth(index)
                .is_some_and(supported)
        };
        match op {
            CliOp::MailSpawn(index, SupervisorSelection::InheritedLegacy, _, capacity) if args.is_empty() && mail(*index) => {
                let start = program.functions.len() + program.mail_actors[*index].start;
                self.output.wanted.insert(start);
                // One local turn at a time. The actor owns its closed bit,
                // next sequence, capacity and number of occupied slots.
                put!(
                    self,
                    "call {} drop i64.const 0 i64.const 0 i64.const {} i64.const 0",
                    function_name(start),
                    capacity.unwrap_or(512)
                );
                self.object(*index as i64, 4);
            }
            CliOp::MailSend(index, 0, schema, _) if args.len() == 2 && mail(*index) => {
                self.all(args)?;
                self.take(2);
                self.scratch = self.scratch.max(3);
                let receive = program.functions.len() + program.mail_actors[*index].receive;
                self.output.wanted.insert(receive);
                let closed = self.output.text("terminated");
                let full = self.output.text("full");
                put!(self, "local.get t0 i32.wrap_i64 local.tee p i64.load offset=8 i64.eqz
                    if open =>i64
                    local.get p i64.load offset=32 local.get p i64.load offset=24 i64.ge_u
                    if full =>i64 i64.const {schema} i64.const 0 i64.const {SEND_ERROR_SCHEMA} i64.const 1 i64.const {full} call sum call sum
                    else
                    local.get p local.get p i64.load offset=32 i64.const 1 i64.add i64.store offset=32
                    local.get p local.get p i64.load offset=16 local.tee t2 i64.const 1 i64.add i64.store offset=16
                    local.get t1 local.get t2 i64.const 0 call {} drop
                    local.get p local.get p i64.load offset=32 i64.const 1 i64.sub i64.store offset=32
                    global.get failed if failed_turn local.get p i64.const 1 i64.store offset=8
                    i32.const 0 global.set failed i32.const 0 global.set error end
                    i64.const {schema} i64.const 1 local.get t2 call sum end
                    else i64.const {schema} i64.const 0 i64.const {SEND_ERROR_SCHEMA} i64.const 3 i64.const {closed} call sum call sum end",
                    function_name(receive));
            }
            CliOp::ActorSpawn(index, SupervisorSelection::InheritedLegacy)
            | CliOp::ActorSpawnV2(index, SupervisorSelection::InheritedLegacy)
                if args.is_empty() && actors().nth(*index).is_some_and(supported) =>
            {
                // The fresh allocation is the incarnation. Never reuse a stopped slot.
                put!(self, "i64.const 0");
                self.object(*index as i64, 1);
            }
            CliOp::ActorAwaitSpawn if args.len() == 1 => self.all(args)?,
            CliOp::ActorStop if args.len() == 1 => {
                self.all(args)?;
                put!(self, "i32.wrap_i64 i64.const 1 i64.store offset=8 i64.const 0");
            }
            CliOp::ActorAwaitDone if args.len() == 1 => {
                self.all(args)?;
                put!(self, "i32.wrap_i64 i64.load offset=8 i64.eqz if live unreachable end i64.const 0");
            }
            CliOp::ActorRequest | CliOp::ActorRequestV2(0) if matches!(args.len(), 2 | 3) && self.kind.is_none() => {
                self.all(args)?;
                let timed = args.len() == 3;
                if timed {
                    self.import("monotonic_ns")?;
                    self.take(4);
                } else {
                    self.take(2);
                }
                // ActorMail header, reply capability (the current receipt),
                // payload, ordinal, staged value, status. Status 0 is missing,
                // 1 committed, 2 stopped. Fresh bump allocations are zeroed.
                put!(
                    self,
                    "i32.const 48 call alloc local.tee p i64.const {MAIL_SCHEMA} i64.store
                    local.get p local.get p i64.extend_i32_u i64.store offset=8
                    local.get p local.get t1 i64.store offset=16"
                );
                if timed {
                    put!(
                        self,
                        "local.get t2 i64.const 0 i64.gt_s local.get t2 i64.const 2147483647 i64.le_s i32.and if valid"
                    );
                }
                put!(
                    self,
                    "local.get t0 i32.wrap_i64 i64.load offset=8 i64.eqz if admitted
                    block dispatched"
                );
                for (index, actor) in actors().enumerate().filter(|(_, actor)| supported(actor)) {
                    let f = actor.function;
                    self.output.wanted.insert(f);
                    put!(
                        self,
                        "local.get t0 i32.wrap_i64 i64.load i64.const {index} i64.eq if receiver
                        local.get p i64.extend_i32_u call {}",
                        function_name(f)
                    );
                    if actor.unary {
                        put!(
                            self,
                            "local.set t1 local.get p local.get t1 i64.store offset=32
                            local.get p i64.const 1 i64.store offset=40"
                        );
                    } else {
                        put!(self, "drop");
                    }
                    // A thrown turn cannot commit an earlier staged response.
                    put!(
                        self,
                        "global.get failed if aborted
                        local.get p i64.const 0 i64.store offset=40
                        local.get t0 i32.wrap_i64 i64.const 1 i64.store offset=8
                        i32.const 0 global.set failed i32.const 0 global.set error end
                        br dispatched end"
                    );
                }
                put!(
                    self,
                    "unreachable end else local.get p i64.const 2 i64.store offset=40 end
                    "
                );
                if timed {
                    // Synchronous guest turns cannot be preempted. Fence commit
                    // with elapsed monotonic time even if the handler succeeded.
                    self.import("monotonic_ns")?;
                    put!(
                        self,
                        "local.get t3 i64.sub local.get t2 i64.const 1000000 i64.mul i64.ge_u
                        if expired local.get p i64.const 3 i64.store offset=40 end
                        else local.get p i64.const 3 i64.store offset=40 end"
                    );
                }
                put!(self, "local.get p i64.extend_i32_u");
            }
            CliOp::ActorStageReply(schema) | CliOp::ActorStageReplyV2(schema) if args.len() == 2 && self.kind.is_some() => {
                self.all(args)?;
                self.take(2);
                put!(
                    self,
                    "local.get t0 i32.wrap_i64 local.tee p i64.load offset=40 i64.eqz
                    if first local.get p local.get t1 i64.store offset=32
                    local.get p i64.const 1 i64.store offset=40 else unreachable end
                    i64.const {schema} i64.const 1 i64.const 0 call sum"
                );
            }
            CliOp::ActorAwaitRequest(schema) | CliOp::ActorAwaitRequestV2(schema) if args.len() == 1 => {
                self.all(args)?;
                let stopped = self.output.text("actor stopped");
                let missing = self.output.text("reply not committed");
                let timeout = self.output.text("Request timed out");
                put!(
                    self,
                    "i32.wrap_i64 local.tee p i64.load offset=40 i64.const 1 i64.eq
                    if success =>i64 i64.const {schema} i64.const 1 local.get p i64.load offset=32 call sum
                    else i64.const {schema} i64.const 0
                    local.get p i64.load offset=40 i64.const 2 i64.eq
                    if send =>i64 i64.const 1 else i64.const 2 end i64.const 1
                    local.get p i64.load offset=40 i64.const 2 i64.eq
                    if message =>i64 i64.const {stopped} else
                    local.get p i64.load offset=40 i64.const 3 i64.eq
                    if timed =>i64 i64.const {timeout} else i64.const {missing} end end"
                );
                self.object(REQUEST_ERROR_SCHEMA, 3);
                put!(self, "call sum end");
            }
            _ => return unsupported(&format!("local actor operation {op:?}")),
        }
        Ok(())
    }
}
