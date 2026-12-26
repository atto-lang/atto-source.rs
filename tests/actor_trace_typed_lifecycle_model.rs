//! Typed finite lifecycle reference. Not a JSON receipt validator or runtime proof.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Spawn(bool),
    Send(u64),
    Start(u64, u64),
    Finish(u64, u64),
    Discard(u64),
    Admit,
    Dispatch,
    ReadEnter(u64),
    ReadExit(u64),
    WriteEnter(u64),
    WriteExit(u64),
    Close,
    Retire,
}
use Kind::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Event {
    pub(crate) actor: u64,
    pub(crate) generation: u64,
    pub(crate) kind: Kind,
}
#[cfg(test)]
fn event(kind: Kind) -> Event {
    Event {
        actor: 1,
        generation: 1,
        kind,
    }
}

#[derive(Default)]
struct Actor {
    generation: u64,
    serial: bool,
    closed: bool,
    fenced: bool,
    retired: bool,
    control: bool,
    ready: VecDeque<u64>,
    active: BTreeMap<u64, u64>,
    readers: BTreeSet<u64>,
    writer: Option<u64>,
}
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) spawns: usize,
    pub(crate) admitted: usize,
    pub(crate) completed: usize,
    pub(crate) discarded: usize,
    pub(crate) control: usize,
    pub(crate) parallel: bool,
    pub(crate) reads: bool,
    pub(crate) cross: bool,
}
pub(crate) fn validate(events: &[Event]) -> Option<Counts> {
    if events.is_empty() || events.len() > 100_000 {
        return None;
    }
    let mut actors: BTreeMap<u64, Actor> = BTreeMap::new();
    let mut messages = BTreeSet::new();
    let mut c = Counts::default();
    for &Event {
        actor,
        generation,
        kind,
    } in events
    {
        if actor == 0 || generation == 0 {
            return None;
        }
        if let Spawn(serial) = kind {
            let expected = match actors.get(&actor) {
                None => 1,
                Some(a) if a.retired => a.generation.checked_add(1)?,
                Some(_) => return None,
            };
            if generation != expected || c.spawns >= 256 {
                return None;
            }
            actors.insert(
                actor,
                Actor {
                    generation,
                    serial,
                    ..Actor::default()
                },
            );
            c.spawns += 1;
            continue;
        }
        let other_active = actors
            .iter()
            .any(|(&id, a)| id != actor && !a.active.is_empty());
        let a = actors.get_mut(&actor)?;
        if a.retired || a.generation != generation {
            return None;
        }
        match kind {
            Spawn(_) => unreachable!(),
            Send(m) => {
                if m == 0 || a.closed || a.fenced || a.ready.len() >= 10_000 || !messages.insert(m)
                {
                    return None;
                }
                a.ready.push_back(m);
                c.admitted += 1;
            }
            Admit => {
                if a.closed || a.fenced || a.control {
                    return None;
                }
                a.control = true;
            }
            Dispatch => {
                if !a.control || a.fenced {
                    return None;
                }
                a.control = false;
                a.fenced = true;
                c.control += 1;
            }
            Start(m, r) => {
                if r == 0
                    || a.control
                    || a.fenced
                    || a.ready.front() != Some(&m)
                    || a.active.contains_key(&r)
                    || (a.serial && !a.active.is_empty())
                    || a.active.len() >= 256
                {
                    return None;
                }
                a.ready.pop_front();
                a.active.insert(r, m);
                c.parallel |= a.active.len() > 1;
                c.cross |= other_active;
            }
            Finish(m, r) => {
                if a.active.get(&r) != Some(&m) || a.readers.contains(&r) || a.writer == Some(r) {
                    return None;
                }
                a.active.remove(&r);
                c.completed += 1;
            }
            Discard(m) => {
                if !a.closed && !a.fenced {
                    return None;
                }
                let i = a.ready.iter().position(|&v| v == m)?;
                a.ready.remove(i);
                c.discarded += 1;
            }
            ReadEnter(r) => {
                if !a.active.contains_key(&r) || a.writer.is_some() || !a.readers.insert(r) {
                    return None;
                }
                c.reads |= a.readers.len() > 1;
            }
            ReadExit(r) => {
                if !a.readers.remove(&r) {
                    return None;
                }
            }
            WriteEnter(r) => {
                if !a.active.contains_key(&r) || !a.readers.is_empty() || a.writer.is_some() {
                    return None;
                }
                a.writer = Some(r);
            }
            WriteExit(r) => {
                if a.writer != Some(r) {
                    return None;
                }
                a.writer = None;
            }
            Close => {
                if a.closed {
                    return None;
                }
                a.closed = true;
            }
            Retire => {
                if !a.closed
                    || a.control
                    || !a.ready.is_empty()
                    || !a.active.is_empty()
                    || !a.readers.is_empty()
                    || a.writer.is_some()
                {
                    return None;
                }
                a.retired = true;
            }
        }
    }
    if actors.is_empty()
        || actors.values().any(|a| !a.retired)
        || c.admitted != c.completed + c.discarded
    {
        return None;
    }
    Some(c)
}
#[cfg(test)]
fn permutations(n: usize, mut check: impl FnMut(&[usize])) {
    fn visit(i: usize, p: &mut [usize], check: &mut impl FnMut(&[usize])) {
        if i == p.len() {
            check(p);
            return;
        }
        for j in i..p.len() {
            p.swap(i, j);
            visit(i + 1, p, check);
            p.swap(i, j);
        }
    }
    let mut p: Vec<_> = (0..n).collect();
    visit(0, &mut p, &mut check);
}
#[cfg(test)]
fn compare(
    prefix: &[Event],
    middle: &[Event],
    suffix: &[Event],
    check: impl Fn(&[Event]) -> Option<Counts>,
    oracle: impl Fn(&[usize]) -> Option<Counts>,
) -> (usize, usize) {
    let mut total = 0;
    let mut accepted = 0;
    permutations(middle.len(), |order| {
        let mut pos = vec![0; order.len()];
        for (i, &v) in order.iter().enumerate() {
            pos[v] = i;
        }
        let rows: Vec<_> = prefix
            .iter()
            .copied()
            .chain(order.iter().map(|&i| middle[i]))
            .chain(suffix.iter().copied())
            .collect();
        let expected = oracle(&pos);
        let actual = check(&rows);
        assert_eq!(actual, expected, "order {order:?}");
        total += 1;
        accepted += usize::from(actual.is_some());
    });
    assert!(accepted > 0 && accepted < total);
    (total, accepted)
}
#[cfg(test)]
fn chain(p: &[usize], ids: &[usize]) -> bool {
    ids.windows(2).all(|w| p[w[0]] < p[w[1]])
}
#[cfg(test)]
fn overlap(p: &[usize], a: usize, b: usize, c: usize, d: usize) -> bool {
    p[a] < p[d] && p[c] < p[b]
}

#[test]
fn lifecycle_permutations() {
    check_lifecycle(validate);
}

#[cfg(test)]
pub(crate) fn check_lifecycle(check: impl Fn(&[Event]) -> Option<Counts> + Copy) {
    let data = [
        Spawn(true),
        Send(1),
        Start(1, 1),
        Finish(1, 1),
        Close,
        Retire,
    ]
    .map(event);
    let control = [
        Spawn(true),
        Send(1),
        Admit,
        Dispatch,
        Discard(1),
        Close,
        Retire,
    ]
    .map(event);
    let lock = [
        Spawn(true),
        Send(1),
        Start(1, 1),
        WriteEnter(1),
        WriteExit(1),
        Finish(1, 1),
        Close,
        Retire,
    ]
    .map(event);
    let d = compare(&[], &data, &[], check, |p| {
        (chain(p, &[0, 1, 2, 3, 5]) && chain(p, &[1, 4, 5])).then_some(Counts {
            spawns: 1,
            admitted: 1,
            completed: 1,
            ..Counts::default()
        })
    });
    let c = compare(&[], &control, &[], check, |p| {
        (chain(p, &[0, 1, 4, 6])
            && chain(p, &[0, 2, 3, 6])
            && chain(p, &[1, 3])
            && chain(p, &[1, 5, 6])
            && chain(p, &[2, 5])
            && (p[3] < p[4] || p[5] < p[4]))
            .then_some(Counts {
                spawns: 1,
                admitted: 1,
                discarded: 1,
                control: 1,
                ..Counts::default()
            })
    });
    let l = compare(&[], &lock, &[], check, |p| {
        (chain(p, &[0, 1, 2, 3, 4, 5, 7]) && chain(p, &[1, 6, 7])).then_some(Counts {
            spawns: 1,
            admitted: 1,
            completed: 1,
            ..Counts::default()
        })
    });
    assert_eq!(d.0 + c.0 + l.0, 46080);
    let mut stale = data;
    stale[3].generation = 2;
    let bad = [
        stale.to_vec(),
        [
            Spawn(true),
            Send(1),
            Start(1, 1),
            Finish(2, 1),
            Close,
            Retire,
        ]
        .map(event)
        .to_vec(),
        [
            Spawn(true),
            Send(1),
            Start(1, 1),
            Finish(1, 1),
            Finish(1, 1),
            Close,
            Retire,
        ]
        .map(event)
        .to_vec(),
        [
            Spawn(true),
            Send(1),
            Admit,
            Start(1, 1),
            Finish(1, 1),
            Dispatch,
            Close,
            Retire,
        ]
        .map(event)
        .to_vec(),
        [
            Spawn(true),
            Send(1),
            Start(1, 1),
            WriteEnter(1),
            Finish(1, 1),
            WriteExit(1),
            Close,
            Retire,
        ]
        .map(event)
        .to_vec(),
        data[..5].to_vec(),
    ];
    assert!(check(&data).is_some());
    for rows in bad {
        assert!(check(&rows).is_none());
    }
    println!(
        "TYPED_LIFECYCLE_REFERENCE_PASS permutations=46080 accepted={} negatives=6",
        d.1 + c.1 + l.1
    );
}

#[test]
fn concurrent_permutations() {
    check_concurrent(validate);
}

#[cfg(test)]
pub(crate) fn check_concurrent(check: impl Fn(&[Event]) -> Option<Counts> + Copy) {
    let suffix = [event(Retire)];
    let middle = [
        Send(1),
        Start(1, 1),
        Finish(1, 1),
        Send(2),
        Start(2, 2),
        Finish(2, 2),
        Close,
    ]
    .map(event);
    let mut total = 0;
    let mut accepted = 0;
    for serial in [true, false] {
        let (n, v) = compare(&[event(Spawn(serial))], &middle, &suffix, check, |p| {
            let par = overlap(p, 1, 2, 4, 5);
            (chain(p, &[0, 1, 2])
                && chain(p, &[3, 4, 5])
                && p[0] < p[6]
                && p[3] < p[6]
                && (p[0] < p[3]) == (p[1] < p[4])
                && (!serial || !par))
                .then_some(Counts {
                    spawns: 1,
                    admitted: 2,
                    completed: 2,
                    parallel: par,
                    ..Counts::default()
                })
        });
        total += n;
        accepted += v;
    }
    let prefix = [Spawn(false), Send(1), Send(2), Start(1, 1), Start(2, 2)].map(event);
    for (w1, w2) in [(false, false), (false, true), (true, true)] {
        let middle = [
            if w1 { WriteEnter(1) } else { ReadEnter(1) },
            if w1 { WriteExit(1) } else { ReadExit(1) },
            if w2 { WriteEnter(2) } else { ReadEnter(2) },
            if w2 { WriteExit(2) } else { ReadExit(2) },
            Finish(1, 1),
            Finish(2, 2),
        ]
        .map(event);
        let (n, v) = compare(
            &prefix,
            &middle,
            &[event(Close), event(Retire)],
            check,
            |p| {
                let intersect = overlap(p, 0, 1, 2, 3);
                (chain(p, &[0, 1, 4]) && chain(p, &[2, 3, 5]) && (!intersect || (!w1 && !w2)))
                    .then_some(Counts {
                        spawns: 1,
                        admitted: 2,
                        completed: 2,
                        parallel: true,
                        reads: intersect,
                        ..Counts::default()
                    })
            },
        );
        total += n;
        accepted += v;
    }
    let second = |kind| Event {
        actor: 2,
        generation: 1,
        kind,
    };
    let prefix = [
        event(Spawn(true)),
        second(Spawn(true)),
        event(Send(1)),
        second(Send(2)),
    ];
    let middle = [
        event(Start(1, 1)),
        event(Finish(1, 1)),
        second(Start(2, 2)),
        second(Finish(2, 2)),
        event(Close),
        second(Close),
    ];
    let (n, v) = compare(
        &prefix,
        &middle,
        &[event(Retire), second(Retire)],
        check,
        |p| {
            (p[0] < p[1] && p[2] < p[3]).then_some(Counts {
                spawns: 2,
                admitted: 2,
                completed: 2,
                cross: overlap(p, 0, 1, 2, 3),
                ..Counts::default()
            })
        },
    );
    total += n;
    accepted += v;
    let next = |kind| Event {
        generation: 2,
        ..event(kind)
    };
    let middle = [
        event(Close),
        event(Retire),
        next(Spawn(false)),
        next(Close),
        next(Retire),
    ];
    let (n, v) = compare(&[event(Spawn(false))], &middle, &[], check, |p| {
        chain(p, &[0, 1, 2, 3, 4]).then_some(Counts {
            spawns: 2,
            ..Counts::default()
        })
    });
    total += n;
    accepted += v;
    assert_eq!(total, 13080);
    let good = [
        event(Spawn(false)),
        event(Send(1)),
        event(Start(1, 1)),
        event(Finish(1, 1)),
        event(Close),
        event(Retire),
        next(Spawn(false)),
        next(Close),
        next(Retire),
    ];
    assert!(check(&good).is_some());
    let mut gap = good;
    gap[6].generation = 3;
    let mut stale = good.to_vec();
    stale.insert(7, event(Close));
    let mut retired = good.to_vec();
    retired.insert(6, event(Retire));
    let mut replay = good.to_vec();
    replay.insert(7, next(Send(1)));
    for rows in [
        gap.to_vec(),
        stale,
        retired,
        replay,
        [Spawn(false), Send(1), Close, Retire].map(event).to_vec(),
        [Spawn(false), Admit, Close, Retire].map(event).to_vec(),
    ] {
        assert!(check(&rows).is_none());
    }
    println!(
        "TYPED_CONCURRENT_REFERENCE_PASS permutations={total} accepted={accepted} negatives=6"
    );
}
