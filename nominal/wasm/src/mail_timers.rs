//! Standalone, serial timers. The host only supplies elapsed time and parking.
//! The actor owns 64 reusable entries of 48 bytes each. Offset 0 is the id
//! (zero for a free entry), then mode, name, duration, deadline and payload.
use super::asm::{Function, Kind::*};
use super::runtime::function;

pub(super) fn functions() -> Vec<Function> {
    vec![
        // Instance-local pairs of (name, actor). Dead actors release their
        // slots lazily. Compare the actor declaration tag before returning it.
        function("directory_op", &[("actor", I64), ("key", I64), ("mode", I64)],
            Some(I64), &[("p", I32), ("end", I32), ("free", I32), ("target", I32)], "
            local.get key i32.wrap_i64 i64.load i64.const 1 i64.sub i64.const 128 i64.ge_u
            if bad i64.const 0 return end
            global.get directory i32.eqz if init
                i32.const 4096 call alloc global.set directory
            end
            global.get directory local.tee p i32.const 4096 i32.add local.set end
            loop scan
                local.get p i64.load offset=8 i32.wrap_i64 local.tee target if used
                    local.get target i64.load offset=8 i64.eqz if live
                        local.get p i64.load local.get key call text_equal i32.wrap_i64 if same
                            local.get mode i64.const 2 i64.eq if lookup
                                local.get target i64.load local.get actor i32.wrap_i64 i64.load i64.eq
                                if match local.get target i64.extend_i32_u return end
                            end
                            local.get mode i64.const 1 i64.eq
                            local.get target local.get actor i32.wrap_i64 i32.eq i32.and if remove
                                local.get p i64.const 0 i64.store offset=8 i64.const 1 return
                            end
                            i64.const 0 return
                        end
                    else local.get p local.set free end
                else local.get p local.set free end
                local.get p i32.const 16 i32.add local.tee p local.get end i32.lt_u br_if scan
            end
            local.get mode i64.eqz local.get actor i32.wrap_i64 i64.load offset=8 i64.eqz i32.and
            local.get free i32.eqz i32.eqz i32.and if bind
                local.get free local.get key i64.store
                local.get free local.get actor i64.store offset=8 i64.const 1 return
            end
            i64.const 0"),
        // The standalone runtime only admits stateless handlers. Keep a
        // circular queue of restart timestamps, bounded by the declared cap.
        function("finish_turn", &[("a", I32)], None, &[], "
            global.get failed if fault
                local.get a i64.const 2 call supervise_exit
                i32.const 0 global.set failed i32.const 0 global.set error
            else
                local.get a i64.load offset=8 i64.const 1 i64.eq if clean
                    local.get a i64.load offset=112 i64.eqz if once return end
                    local.get a i64.const 1 call supervise_exit
                end
            end"),
        function("supervise_exit", &[("a", I32), ("reason", I64)], None,
            &[("limit", I32), ("q", I32), ("slot", I32), ("now", I64)], "
            local.get a i64.load offset=80 i64.eqz
            local.get a i64.load offset=72 i64.const -1 i64.eq i32.or if independent
                local.get a local.get reason i64.store offset=8 return
            end
            local.get a i64.load offset=72 i32.wrap_i64 local.tee limit if retry
                global.get restart_history local.tee q i32.eqz if first
                    local.get limit i32.const 1 i32.add i32.const 8 i32.mul call alloc local.set q
                    local.get q global.set restart_history
                end
                local.get q local.get q i32.load i32.const 8 i32.mul i32.add local.set slot
                call monotonic_ns local.set now
                local.get slot i64.load offset=8 i64.eqz
                local.get now local.get slot i64.load offset=8 i64.sub
                local.get a i64.load offset=80 i64.ge_u i32.or if allow
                    local.get slot local.get now i64.store offset=8
                    local.get q local.get q i32.load i32.const 1 i32.add i32.store
                    local.get q i32.load local.get limit i32.eq if wrap
                        local.get q i32.const 0 i32.store
                    end
                    local.get a i64.const 0 i64.store offset=8
                    local.get a local.get a i64.load offset=96 i64.const 1 i64.add i64.store offset=96
                    local.get a i64.const 0 i64.store offset=64
                    local.get a i64.const 0 i64.store offset=40
                    local.get a i64.load offset=104 i64.eqz if single return end
                    global.get supervisor_children local.set q
                    block complete_group loop group
                        local.get q i32.eqz br_if complete_group
                        local.get q local.get a i32.eq if origin
                            local.get a i64.load offset=104 i64.const 2 i64.eq br_if complete_group
                        else
                            local.get q i64.load offset=8 i64.eqz if active
                                local.get q i64.const 0 i64.store offset=40
                                local.get q i64.const 0 i64.store offset=64
                                local.get q i64.load offset=72 i64.const -1 i64.eq if temporary
                                    local.get q i64.const 1 i64.store offset=8
                                else
                                    local.get q local.get q i64.load offset=96 i64.const 1 i64.add i64.store offset=96
                                end
                            end
                        end
                        local.get q i32.load offset=88 local.set q br group
                    end end
                    return
                end
            end
            local.get a local.get reason i64.store offset=8
            i32.const 1 global.set supervisor_failed
            global.get supervisor_children local.set q
            block complete loop siblings
                local.get q i32.eqz br_if complete
                local.get q i64.load offset=8 i64.eqz if live
                    local.get q i64.const 1 i64.store offset=8
                    local.get q i64.const 0 i64.store offset=40
                end
                local.get q i32.load offset=88 local.set q br siblings
            end end"),
        function("alarm", &[("key", I64), ("delay", I64), ("payload", I64), ("mode", I64)],
            Some(I64), &[("a", I32), ("p", I32), ("end", I32), ("slot", I32), ("id", I64)], "
            global.get timer_owner local.tee a i32.eqz if no_owner unreachable end
            local.get mode i64.eqz if stop local.get a i64.const 1 i64.store offset=8 i64.const 0 return end
            local.get mode i64.const 7 i64.eq if completion
                local.get key i64.const 86400000 i64.gt_u if failed
                    i64.const 0 local.set delay
                else
                    local.get delay local.set payload local.get key local.set delay
                end
            end
            local.get delay i64.const 2147483647 i64.gt_u if bad unreachable end
            local.get mode i64.const 2 i64.eq local.get mode i64.const 6 i64.eq i32.or
            local.get delay i64.eqz i32.and if zero unreachable end
            local.get mode i64.const 3 i64.eq local.get mode i64.const 5 i64.eq i32.or if named
                local.get key i32.wrap_i64 i64.load i64.const 1 i64.sub i64.const 128 i64.ge_u if name_bad unreachable end
            end
            local.get a i64.load offset=40 i32.wrap_i64 local.tee p i32.eqz if first
                local.get a i32.const 3072 call alloc local.tee p i64.extend_i32_u i64.store offset=40
            end
            local.get p i32.const 3072 i32.add local.set end
            block found loop scan
                local.get p i64.load i64.eqz if empty
                    local.get slot i32.eqz if remember local.get p local.set slot end
                else
                    local.get mode i64.const 4 i64.eq if handle
                        local.get p i64.load local.get key i64.eq if cancel
                            local.get p i64.const 0 i64.store i64.const 1 return
                        end
                    end
                    local.get mode i64.const 6 i64.eq local.get p i64.load offset=8 i64.const 6 i64.eq i32.and
                    if idle local.get p local.set slot br found end
                    local.get mode i64.const 3 i64.eq local.get mode i64.const 5 i64.eq i32.or
                    local.get p i64.load offset=8 i64.const 3 i64.eq i32.and if named_slot
                        local.get p i64.load offset=16 local.get key call text_equal i32.wrap_i64 if same
                            local.get mode i64.const 5 i64.eq if cancel_name
                                local.get p i64.const 0 i64.store i64.const 1 return
                            end
                            local.get p local.set slot br found
                        end
                    end
                end
                local.get p i32.const 48 i32.add local.tee p local.get end i32.lt_u br_if scan
            end end
            local.get mode i64.const 4 i64.eq local.get mode i64.const 5 i64.eq i32.or if absent i64.const 0 return end
            local.get slot i32.eqz if full unreachable end
            local.get a local.get a i64.load offset=48 i64.const 1 i64.add local.tee id i64.store offset=48
            local.get slot local.get id i64.store
            local.get slot local.get mode i64.store offset=8
            local.get slot local.get key i64.store offset=16
            local.get slot local.get delay i64.const 1000000 i64.mul local.tee delay i64.store offset=24
            local.get slot call monotonic_ns local.get delay i64.add i64.store offset=32
            local.get slot local.get payload i64.store offset=40
            local.get id"),
        function("activity", &[("a", I32)], None, &[("p", I32), ("end", I32)], "
            local.get a i64.load offset=40 i32.wrap_i64 local.tee p i32.eqz if none return end
            local.get p i32.const 3072 i32.add local.set end
            loop scan
                local.get p i64.load i64.eqz if free else
                    local.get p i64.load offset=8 i64.const 6 i64.eq if idle
                        local.get p call monotonic_ns local.get p i64.load offset=24 i64.add i64.store offset=32 return
                    end
                end
                local.get p i32.const 48 i32.add local.tee p local.get end i32.lt_u br_if scan
            end"),
        function("next_alarm", &[("a", I32)], Some(I64), &[("p", I32), ("end", I32), ("slot", I32), ("due", I64), ("now", I64)], "
            local.get a i64.load offset=40 i32.wrap_i64 local.tee p i32.eqz if never unreachable end
            local.get p i32.const 3072 i32.add local.set end
            i64.const -1 local.set due
            loop scan
                local.get p i64.load i64.eqz if free else
                    local.get p i64.load offset=32 local.get due i64.lt_u if earlier
                        local.get p local.set slot local.get p i64.load offset=32 local.set due
                    end
                end
                local.get p i32.const 48 i32.add local.tee p local.get end i32.lt_u br_if scan
            end
            local.get slot i32.eqz if empty unreachable end
            loop park
                call monotonic_ns local.tee now local.get due i64.lt_u if early
                    local.get due local.get now i64.sub call park_ns br park
                end
            end
            local.get slot i64.load offset=8 i64.const 2 i64.eq if periodic
                local.get slot local.get now local.get slot i64.load offset=24 i64.add i64.store offset=32
            else local.get slot i64.const 0 i64.store end
            local.get a call activity
            local.get slot i64.load offset=40"),
    ]
}
