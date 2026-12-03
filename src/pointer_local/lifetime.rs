//! Internal proof IR for one initialized int place, one readonly pointer and
//! one copied int. This verifies a finite forward-only CFG before erasure.
//! IDs are resolved by the caller; this is not general typed MIR, SSA or NLL.
//! The source recognizer emits a single block or one explicit release diamond.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Handle(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CopySlot(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    Init(Place),
    Acquire(Place, Handle),
    Read(Handle, CopySlot),
    Release(Handle),
    UseCopy(CopySlot),
    // Total, effect-free comparison of an already copied integer.
    GuardCopy(CopySlot),
    Effect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Multi-block and non-return exits are proof-IR tests only for now.
pub(super) enum Exit {
    Return,
    Jump(usize),
    Branch(usize, usize),
    // Reserved proof-IR exit forms. No current source admission for these.
    Unwind,
    Suspend,
}

#[derive(Debug)]
pub(super) struct Block<'a> {
    pub events: &'a [Event],
    pub exit: Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Empty, Ready, Live, Read, Released }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error { Identity, Budget, Edge, Unreachable, Join, Lifetime }

/// Validate all paths with exact-state joins, no recursion or path explosion.
/// Requiring forward edges excludes loops (including live-loan backedges).
/// Every reachable terminal requires exactly one acquire, read and release.
/// Unreachable blocks are rejected, never silently dropped.
pub(super) fn verify(
    place: Place, handle: Handle, copy: CopySlot, blocks: &[Block<'_>],
) -> Result<(), Error> {
    if place.0 == handle.0 || place.0 == copy.0 || handle.0 == copy.0 {
        return Err(Error::Identity);
    }
    if blocks.is_empty() || blocks.len() > 64 { return Err(Error::Budget); }
    let mut incoming = [None; 64];
    incoming[0] = Some(State::Empty);
    let mut fuel = 512usize;
    for (i, block) in blocks.iter().enumerate() {
        let mut state = incoming[i].ok_or(Error::Unreachable)?;
        for &event in block.events {
            fuel = fuel.checked_sub(1).ok_or(Error::Budget)?;
            state = match event {
                Event::Init(p) if p == place && state == State::Empty => State::Ready,
                Event::Acquire(p,h) if p == place && h == handle && state == State::Ready => State::Live,
                Event::Read(h,s) if h == handle && s == copy && state == State::Live => State::Read,
                Event::Release(h) if h == handle && state == State::Read => State::Released,
                Event::UseCopy(s) if s == copy && state == State::Released => State::Released,
                Event::GuardCopy(s) if s == copy && state == State::Read => State::Read,
                Event::Effect if state == State::Released => State::Released,
                _ => return Err(Error::Lifetime),
            };
        }
        let mut propagate = |to: usize| -> Result<(), Error> {
            if to <= i || to >= blocks.len() { return Err(Error::Edge); }
            if incoming[to].is_some_and(|old| old != state) { return Err(Error::Join); }
            incoming[to] = Some(state);
            Ok(())
        };
        match block.exit {
            Exit::Return | Exit::Unwind | Exit::Suspend => {
                if state != State::Released { return Err(Error::Lifetime); }
            }
            Exit::Jump(to) => propagate(to)?,
            Exit::Branch(a,b) => { propagate(a)?; propagate(b)?; }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const P: Place = Place(0);
    const H: Handle = Handle(1);
    const C: CopySlot = CopySlot(2);
    const FULL: [Event;4] = [Event::Init(P),Event::Acquire(P,H),Event::Read(H,C),Event::Release(H)];
    fn run(blocks: &[Block<'_>]) -> Result<(), Error> { verify(P,H,C,blocks) }
    fn block(events: &[Event], exit: Exit) -> Block<'_> { Block{events,exit} }

    #[test]
    fn all_terminal_kinds_require_release() {
        for exit in [Exit::Return,Exit::Unwind,Exit::Suspend] {
            assert_eq!(run(&[block(&FULL,exit)]),Ok(()));
            for end in 0..FULL.len() {
                assert_eq!(run(&[block(&FULL[..end],exit)]),Err(Error::Lifetime));
            }
        }
    }

    #[test]
    fn diamond_requires_equal_incoming_state() {
        let prefix = [FULL[0], FULL[1], FULL[2], Event::GuardCopy(C)];
        let release = &FULL[3..];
        assert_eq!(run(&[
            block(&prefix,Exit::Branch(1,2)),block(release,Exit::Jump(3)),
            block(release,Exit::Jump(3)),block(&[Event::UseCopy(C)],Exit::Return)
        ]),Ok(()));
        assert_eq!(run(&[
            block(&prefix,Exit::Branch(1,2)),block(release,Exit::Jump(3)),
            block(&[],Exit::Jump(3)),block(&[],Exit::Return)
        ]),Err(Error::Join));
    }

    #[test]
    fn guard_requires_the_authenticated_copy_after_read() {
        for n in 0..3 {
            let mut events = FULL[..n].to_vec();
            events.push(Event::GuardCopy(C));
            events.extend_from_slice(&FULL[n..]);
            assert_eq!(run(&[block(&events,Exit::Return)]),Err(Error::Lifetime));
        }
        let mut events = FULL[..3].to_vec();
        events.extend([Event::GuardCopy(CopySlot(99)),FULL[3]]);
        assert_eq!(run(&[block(&events,Exit::Return)]),Err(Error::Lifetime));
    }

    #[test]
    fn graph_identity_and_budget_fail_closed() {
        assert_eq!(verify(P,Handle(0),C,&[block(&FULL,Exit::Return)]),Err(Error::Identity));
        assert_eq!(run(&[block(&FULL,Exit::Jump(0))]),Err(Error::Edge));
        assert_eq!(run(&[block(&FULL,Exit::Jump(1))]),Err(Error::Edge));
        assert_eq!(run(&[block(&FULL,Exit::Return),block(&[],Exit::Return)]),Err(Error::Unreachable));
        assert_eq!(run(&[]),Err(Error::Budget));
        let mut many = FULL.to_vec();
        many.extend(std::iter::repeat_n(Event::Effect, 509));
        assert_eq!(run(&[block(&many,Exit::Return)]),Err(Error::Budget));
    }

    #[test]
    fn exhaustive_short_traces_match_independent_language_oracle() {
        // Enumerate all sequences of length 0..6 from legal, wrong-ID and
        // effect events. Oracle: exactly the required four-event prefix,
        // then zero or more copy uses or effects; nothing else.
        let alphabet = [Event::Init(P),Event::Acquire(P,H),Event::Read(H,C),
            Event::Release(H),Event::UseCopy(C),Event::Effect,
            Event::Read(Handle(99),C),Event::Release(Handle(99))];
        for len in 0..=6 {
            for mut ordinal in 0..alphabet.len().pow(len as u32) {
                let mut events = Vec::with_capacity(len);
                for _ in 0..len {
                    events.push(alphabet[ordinal % alphabet.len()]);
                    ordinal /= alphabet.len();
                }
                let expected = events.starts_with(&FULL) &&
                    events[4..].iter().all(|e| matches!(e,Event::UseCopy(C)|Event::Effect));
                assert_eq!(run(&[block(&events,Exit::Return)]).is_ok(),expected,"{events:?}");
            }
        }
    }
}
