// Append to the pinned real mutex host coordinator during verification.
// Experimental host adapter only; no guest imports or scheduler authentication.
// Legacy task IDs occupy 1..=1024. Reusable tasks use a disjoint ID namespace
// and the globally minted kernel scope as segment. Storage quota is separate
// from the monotonic issue counter. All mutations use the same host arbiter.
#[cfg(test)]
mod reusable_admission_v1 {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct ReusableKernel {
        host: HostTaskLockKernel,
        next: AtomicU64,
    }

    impl ReusableKernel {
        fn new(domain: Domain) -> Result<Self, Error> {
            Ok(Self {
                host: HostTaskLockKernel::new(domain)?,
                next: AtomicU64::new(TaskScopeLockCoordinator::MAX_TASKS as u64 + 1),
            })
        }

        fn issue(&self, parent: Option<Continuation>) -> Result<Continuation, Error> {
            self.host.try_with_core(|core| {
                let id = self.next.load(Ordering::Relaxed);
                let after = id.checked_add(1).ok_or(Error::Exhausted)?;
                let who = Continuation {
                    domain: core.domain, logical_task: id, segment: self.host.scope_id,
                };
                core.register(who, parent)?;
                self.next.store(after, Ordering::Relaxed);
                Ok(who)
            })
        }

        // Certification and storage reclamation are separate. Never remove
        // a retained parent while any child record still refers to its ID.
        // Audit both forward and reverse indexes before removing a record.
        fn reclaim(&self, who: Continuation) -> Result<(), Error> {
            self.host.try_with_core(|core| {
                let task = core.registered(who)?;
                if !task.physically_retired || task.cleanup_failed
                    || !task.guest_exited || !task.notifications_drained
                    || !task.guards.all_local_locks_released()
                    || !task.waiting.is_empty() || !task.unclaimed.is_empty()
                    || task.parked_lock.is_some()
                    || core.tasks.values().any(|t| t.parent == Some(who.logical_task))
                    || core.ready_ids.contains_key(&who.logical_task)
                    || core.ready.iter().any(|c| *c == who)
                    || core.locks.values().any(|q|
                        q.owner.is_some_and(|t| t.continuation == who)
                        || q.wakeup.is_some_and(|t| t.continuation == who)
                        || q.waiting.iter().any(|t| t.continuation == who))
                {
                    return Err(Error::NotQuiescent);
                }
                core.tasks.remove(&who.logical_task);
                Ok(())
            })
        }
    }

    fn domain() -> Domain { Domain {tenant: 1, actor: 2, incarnation: 3} }

    fn settle(k: &ReusableKernel, t: Continuation) {
        k.host.trusted_exit(t).unwrap();
        k.host.trusted_notifications_drained(t).unwrap();
        k.host.try_retire(t).unwrap();
    }

    #[test]
    fn reusable_actual_coordinator_4096_epochs() {
        let k = ReusableKernel::new(domain()).unwrap();
        let lock = k.host.add_mutex(2).unwrap();
        let mut old = Vec::new();
        for _ in 0..4096 {
            let t = k.issue(None).unwrap();
            let ticket = match k.host.acquire(t, lock).unwrap() {
                Admission::Granted(t) => t, _ => panic!("not free"),
            };
            k.host.claim(t, lock, ticket).unwrap();
            assert_eq!(k.reclaim(t), Err(Error::NotQuiescent));
            if let Some(&(prev, prev_ticket)) = old.last() {
                assert_eq!(k.host.cancel(prev), Err(Error::UnknownTask));
                assert!(k.host.claim(t, lock, prev_ticket).is_err());
                assert_eq!(k.reclaim(prev), Err(Error::UnknownTask));
            }
            assert_eq!(k.host.trusted_exit(t).unwrap(), vec![lock]);
            assert_eq!(k.host.try_retire(t), Err(Error::NotQuiescent));
            k.host.trusted_notifications_drained(t).unwrap();
            k.host.try_retire(t).unwrap();
            k.reclaim(t).unwrap();
            assert_eq!(k.reclaim(t), Err(Error::UnknownTask));
            assert_eq!(k.host.try_with_core(|c| Ok(c.tasks.len())).unwrap(),0);
            old.push((t,ticket));
        }
        let t = k.issue(None).unwrap();
        for (prev, ticket) in old {
            assert_ne!(prev, t);
            assert_eq!(k.host.cancel(prev), Err(Error::UnknownTask));
            assert!(k.host.claim(t, lock, ticket).is_err());
        }
        settle(&k,t); k.reclaim(t).unwrap();
        println!("REUSABLE_ACTUAL_EPOCHS_PASS epochs=4096 historical_pairs=4096");
    }

    #[test]
    fn reusable_capacity_is_live_records_not_lifetime() {
        let k = ReusableKernel::new(domain()).unwrap();
        let tasks: Vec<_> = (0..TaskScopeLockCoordinator::MAX_TASKS)
            .map(|_| k.issue(None).unwrap()).collect();
        let before = k.next.load(Ordering::Relaxed);
        assert_eq!(k.issue(None), Err(Error::Exhausted));
        assert_eq!(k.next.load(Ordering::Relaxed),before);
        settle(&k,tasks[0]);
        assert_eq!(k.issue(None), Err(Error::Exhausted));
        k.reclaim(tasks[0]).unwrap();
        let fresh = k.issue(None).unwrap();
        assert_ne!(fresh,tasks[0]);
        assert_eq!(fresh.logical_task,before);
        assert_eq!(k.issue(None), Err(Error::Exhausted));
        for t in tasks.into_iter().skip(1).chain([fresh]) { settle(&k,t);k.reclaim(t).unwrap(); }
        assert_eq!(k.host.try_with_core(|c|Ok(c.tasks.len())).unwrap(),0);
    }

    #[test]
    fn retained_child_blocks_parent_reclaim_and_exhaustion_does_not_block_cleanup() {
        let k = ReusableKernel::new(domain()).unwrap();
        let root = k.issue(None).unwrap();
        let child = k.issue(Some(root)).unwrap();
        k.host.trusted_exit(root).unwrap();
        k.host.trusted_notifications_drained(root).unwrap();
        assert_eq!(k.host.try_retire(root),Err(Error::NotQuiescent));
        settle(&k,child);
        k.host.try_retire(root).unwrap();
        assert_eq!(k.reclaim(root),Err(Error::NotQuiescent));
        k.reclaim(child).unwrap(); k.reclaim(root).unwrap();
        k.next.store(u64::MAX-1,Ordering::Relaxed);
        let last=k.issue(None).unwrap();
        assert_eq!(last.logical_task,u64::MAX-1);
        assert_eq!(k.issue(None),Err(Error::Exhausted));
        settle(&k,last);k.reclaim(last).unwrap();
        assert_eq!(k.issue(None),Err(Error::Exhausted));
    }

    #[test]
    fn same_domain_scope_and_legacy_namespace_are_disjoint() {
        let a=ReusableKernel::new(domain()).unwrap();
        let b=ReusableKernel::new(domain()).unwrap();
        let legacy=HostTaskLockKernel::new(domain()).unwrap();
        let x=a.issue(None).unwrap();let y=b.issue(None).unwrap();
        let z=legacy.issue(None).unwrap();
        assert_eq!(x.logical_task,y.logical_task);
        assert_ne!(x.segment,y.segment);
        assert_ne!(x.logical_task,z.logical_task);
        assert!(a.host.cancel(y).is_err());
        assert!(a.host.cancel(z).is_err());
        assert!(a.reclaim(y).is_err());
        settle(&a,x);a.reclaim(x).unwrap();
        settle(&b,y);b.reclaim(y).unwrap();
    }
}
