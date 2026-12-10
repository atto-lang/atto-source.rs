//! Typed placement policy normalization. Host-side planning only; no guest admission,
//! worker reservation, or OS affinity calls. The scheduler must revalidate live
//! inventory and all authoritative ceilings at the admission linearization point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Default,
    Unbound,
    PreferWorker(u32),
    PreferCpu(u32),
    PinWorker(u32),
    PinThread(u64),
    PinCpu(u32),
    DedicatedThread,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parallelism {
    Fixed(u32),
    PoolSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskSchedulingOptions {
    pub affinity: Affinity,
    pub telemetry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActorSchedulingOptions {
    pub affinity: Affinity,
    pub telemetry: bool,
    pub max_parallelism: Parallelism,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub prefer_worker: bool,
    pub prefer_cpu: bool,
    pub pin_worker: bool,
    pub pin_thread: bool,
    pub pin_cpu: bool,
    pub dedicated_thread: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ceilings {
    pub declaration: u32,
    pub tenant: u32,
    pub global: u32,
    pub eligible_workers: u32,
    pub serial: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    InvalidParallelism,
    DeclarationExceeded,
    SingleCarrierRequired,
    UnsupportedAffinity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacementPlan {
    pub affinity: Affinity,
    pub telemetry: bool,
    pub effective_parallelism: u32,
}

fn single_carrier(a: Affinity) -> bool {
    matches!(a, Affinity::PinWorker(_) | Affinity::PinThread(_) |
        Affinity::PinCpu(_) | Affinity::DedicatedThread)
}

fn supported(a: Affinity, c: Capabilities) -> bool {
    match a {
        Affinity::Default | Affinity::Unbound => true,
        Affinity::PreferWorker(_) => c.prefer_worker,
        Affinity::PreferCpu(_) => c.prefer_cpu,
        Affinity::PinWorker(_) => c.pin_worker,
        Affinity::PinThread(_) => c.pin_thread,
        Affinity::PinCpu(_) => c.pin_cpu,
        Affinity::DedicatedThread => c.dedicated_thread,
    }
}

/// Pure planning: a nonzero ceiling does not prove capacity, target identity,
/// host permission, freshness or a reservation. No caller-supplied bit grants
/// authority. Only an internal scheduler may consume the plan after rechecks.
pub fn actor_plan(
    options: ActorSchedulingOptions,
    caps: Ceilings,
    capabilities: Capabilities,
) -> Result<PlacementPlan, PolicyError> {
    if caps.declaration == 0 {
        return Err(PolicyError::InvalidParallelism);
    }
    let requested = match options.max_parallelism {
        Parallelism::Fixed(0) => return Err(PolicyError::InvalidParallelism),
        Parallelism::Fixed(n) if n > caps.declaration => {
            return Err(PolicyError::DeclarationExceeded);
        }
        Parallelism::Fixed(n) => n,
        Parallelism::PoolSize => caps.declaration,
    };
    if (caps.serial || single_carrier(options.affinity))
        && options.max_parallelism != Parallelism::Fixed(1)
    {
        return Err(PolicyError::SingleCarrierRequired);
    }
    if !supported(options.affinity, capabilities) {
        return Err(PolicyError::UnsupportedAffinity);
    }
    Ok(PlacementPlan {
        affinity: options.affinity,
        telemetry: options.telemetry,
        effective_parallelism: requested
            .min(caps.tenant)
            .min(caps.global)
            .min(caps.eligible_workers),
    })
}

pub fn task_plan(
    options: TaskSchedulingOptions,
    caps: Ceilings,
    capabilities: Capabilities,
) -> Result<PlacementPlan, PolicyError> {
    actor_plan(
        ActorSchedulingOptions {
            affinity: options.affinity,
            telemetry: options.telemetry,
            max_parallelism: Parallelism::Fixed(1),
        },
        caps,
        capabilities,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Capabilities = Capabilities {
        prefer_worker: true, prefer_cpu: true, pin_worker: true,
        pin_thread: true, pin_cpu: true, dedicated_thread: true,
    };
    const NONE: Capabilities = Capabilities {
        prefer_worker: false, prefer_cpu: false, pin_worker: false,
        pin_thread: false, pin_cpu: false, dedicated_thread: false,
    };

    #[test]
    fn exhaustive_small_ceiling_product() {
        let mut cases = 0;
        for declaration in 1..=4 {
            for tenant in 0..=4 {
                for global in 0..=4 {
                    for eligible_workers in 0..=4 {
                        for requested in 1..=5 {
                            for serial in [false, true] {
                                for strict in [false, true] {
                                    let affinity = if strict {
                                        Affinity::PinWorker(0)
                                    } else {
                                        Affinity::Unbound
                                    };
                                    let result = actor_plan(
                                        ActorSchedulingOptions {
                                            affinity,
                                            telemetry: true,
                                            max_parallelism: Parallelism::Fixed(requested),
                                        },
                                        Ceilings { declaration, tenant, global, eligible_workers, serial },
                                        ALL,
                                    );
                                    if requested > declaration || (serial || strict) && requested != 1 {
                                        assert!(result.is_err());
                                    } else {
                                        let plan = result.unwrap();
                                        assert_eq!(plan.effective_parallelism,
                                            [requested, tenant, global, eligible_workers].into_iter().min().unwrap());
                                        assert_eq!(plan.affinity, affinity);
                                        assert!(plan.telemetry);
                                    }
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 10_000);
    }

    #[test]
    fn unsupported_policies_never_fall_back() {
        let caps = Ceilings {
            declaration: 8, tenant: 8, global: 8, eligible_workers: 8, serial: false,
        };
        for affinity in [
            Affinity::PreferWorker(0), Affinity::PreferCpu(0),
            Affinity::PinWorker(0), Affinity::PinThread(0),
            Affinity::PinCpu(0), Affinity::DedicatedThread,
        ] {
            assert_eq!(task_plan(TaskSchedulingOptions { affinity, telemetry: false }, caps, NONE),
                Err(PolicyError::UnsupportedAffinity));
        }
        for affinity in [Affinity::Default, Affinity::Unbound] {
            let plan = task_plan(TaskSchedulingOptions { affinity, telemetry: false }, caps, NONE).unwrap();
            assert_eq!(plan.effective_parallelism, 1);
            assert_eq!(plan.affinity, affinity);
        }
    }

    #[test]
    fn pool_size_is_elastic_but_not_a_strict_single_carrier_policy() {
        let caps = Ceilings {
            declaration: 8, tenant: 4, global: 7, eligible_workers: 2, serial: false,
        };
        let mut options = ActorSchedulingOptions {
            affinity: Affinity::Unbound, telemetry: false, max_parallelism: Parallelism::PoolSize,
        };
        assert_eq!(actor_plan(options, caps, ALL).unwrap().effective_parallelism, 2);
        assert_eq!(actor_plan(options, Ceilings { eligible_workers: 0, ..caps }, ALL)
            .unwrap().effective_parallelism, 0);
        options.affinity = Affinity::PinWorker(0);
        assert_eq!(actor_plan(options, caps, ALL), Err(PolicyError::SingleCarrierRequired));
        options.max_parallelism = Parallelism::Fixed(0);
        assert_eq!(actor_plan(options, caps, ALL), Err(PolicyError::InvalidParallelism));
    }
}
