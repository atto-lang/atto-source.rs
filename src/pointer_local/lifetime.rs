//! Internal proof IR for independent initialized int places, readonly pointers
//! and copied integers. Verifies finite forward-only CFGs before erasure.
//! IDs are resolved by the caller; this is not general typed MIR, SSA or NLL.
//! Source admission emits up to eight independent lanes in a single block,
//! or one release diamond with complete lane release on both arms.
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

const MAX_LANES: usize = 8;
const MAX_BLOCKS: usize = 64;
const MAX_EVENTS: usize = 512;

/// A declaration triple, with independent identities in a shared namespace.
/// Shared owners and aliased destinations are deliberately not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lane {
    pub place: Place,
    pub handle: Handle,
    pub copy: CopySlot,
}

/// Existing single-pointer source lowering retains the same contract.
pub(super) fn verify(
    place: Place, handle: Handle, copy: CopySlot, blocks: &[Block<'_>],
) -> Result<(), Error> {
    verify_many(&[Lane { place, handle, copy }], blocks)
}

/// Verify bounded independent lifetimes, with exact vector-state joins.
/// No recursion, unbounded allocation, graph path enumeration or backedges.
/// All declared lanes must be released before host effects or terminal exits.
pub(super) fn verify_many(lanes: &[Lane], blocks: &[Block<'_>]) -> Result<(), Error> {
    validate_shape(lanes,blocks)?;
    let mut incoming = [None; MAX_BLOCKS];
    incoming[0] = Some([State::Empty; MAX_LANES]);
    let mut fuel = MAX_EVENTS;
    for (i, block) in blocks.iter().enumerate() {
        let mut state = incoming[i].ok_or(Error::Unreachable)?;
        transfer(lanes,block.events,&mut state,&mut fuel)?;
        let mut propagate = |to: usize| -> Result<(), Error> {
            if to <= i || to >= blocks.len() { return Err(Error::Edge); }
            if incoming[to].is_some_and(|old| old != state) { return Err(Error::Join); }
            incoming[to] = Some(state);
            Ok(())
        };
        match block.exit {
            Exit::Return | Exit::Unwind | Exit::Suspend => {
                if !all_released(lanes,&state) { return Err(Error::Lifetime); }
            }
            Exit::Jump(to) => propagate(to)?,
            Exit::Branch(a,b) => { propagate(a)?; propagate(b)?; }
        }
    }
    Ok(())
}

fn validate_shape(lanes:&[Lane],blocks:&[Block<'_>])->Result<(),Error>{
    if lanes.is_empty() || lanes.len() > MAX_LANES
        || blocks.is_empty() || blocks.len() > MAX_BLOCKS {
        return Err(Error::Budget);
    }
    let mut identities = [0u32; MAX_LANES * 3];
    let mut used = 0;
    for lane in lanes {
        for id in [lane.place.0, lane.handle.0, lane.copy.0] {
            if identities[..used].contains(&id) { return Err(Error::Identity); }
            identities[used] = id;
            used += 1;
        }
    }

    Ok(())
}

fn all_released(lanes:&[Lane],state:&[State;MAX_LANES])->bool {
    state[..lanes.len()].iter().all(|s|*s==State::Released)
}

fn transfer(lanes:&[Lane],events:&[Event],state:&mut [State;MAX_LANES],fuel:&mut usize)->Result<(),Error>{
        for &event in events {
            *fuel = fuel.checked_sub(1).ok_or(Error::Budget)?;
            if event == Event::Effect {
                if !all_released(lanes,state) { return Err(Error::Lifetime); }
                continue;
            }
            if matches!(event, Event::UseCopy(_)) && !all_released(lanes,state) {
                return Err(Error::Lifetime);
            }
            let (idx, required, next) = match event {
                Event::Init(p) => (lanes.iter().position(|l| l.place == p), State::Empty, State::Ready),
                Event::Acquire(p,h) => (lanes.iter().position(|l| l.place == p && l.handle == h), State::Ready, State::Live),
                Event::Read(h,s) => (lanes.iter().position(|l| l.handle == h && l.copy == s), State::Live, State::Read),
                Event::Release(h) => (lanes.iter().position(|l| l.handle == h), State::Read, State::Released),
                Event::UseCopy(s) => (lanes.iter().position(|l| l.copy == s), State::Released, State::Released),
                Event::GuardCopy(s) => (lanes.iter().position(|l| l.copy == s), State::Read, State::Read),
                Event::Effect => unreachable!("handled above"),
            };
            let idx = idx.ok_or(Error::Lifetime)?;
            if state[idx] != required { return Err(Error::Lifetime); }
            state[idx] = next;
        }
    Ok(())
}

/// Experimental exact-state fixed point. Test-only until loop source lowering
/// has an authenticated condition and an explicit termination/effect policy.
/// This proves a lifetime invariant, not termination. Every reachable edge
/// must agree with its target's unique incoming state, including backedges.
/// A block is visited at most once; equal states do not re-enqueue it.
#[cfg(test)]
pub(super) fn verify_invariant_cycles(lanes:&[Lane],blocks:&[Block<'_>])->Result<(),Error>{
    validate_shape(lanes,blocks)?;
    let mut incoming=[None;MAX_BLOCKS];
    incoming[0]=Some([State::Empty;MAX_LANES]);
    let mut queue=[0usize;MAX_BLOCKS];
    let (mut read,mut write)=(0usize,1usize);
    let mut fuel=MAX_EVENTS;
    let mut terminals=0u64;
    // Reverse edges for a bounded structural exit-reachability check.
    let mut predecessors=[0u64;MAX_BLOCKS];
    while read<write {
        let i=queue[read];read+=1;
        let mut state=incoming[i].ok_or(Error::Unreachable)?;
        transfer(lanes,blocks[i].events,&mut state,&mut fuel)?;
        let mut propagate=|to:usize|->Result<(),Error>{
            if to>=blocks.len(){return Err(Error::Edge);}
            predecessors[to]|=1u64<<i;
            if let Some(old)=incoming[to] {
                if old!=state {return Err(Error::Join);}
            } else {
                if write>=MAX_BLOCKS {return Err(Error::Budget);}
                incoming[to]=Some(state);
                queue[write]=to;write+=1;
            }
            Ok(())
        };
        match blocks[i].exit {
            Exit::Return|Exit::Unwind|Exit::Suspend=>{
                if !all_released(lanes,&state){return Err(Error::Lifetime);}
                terminals|=1u64<<i;
            }
            Exit::Jump(to)=>propagate(to)?,
            Exit::Branch(a,b)=>{propagate(a)?;propagate(b)?;}
        }
    }
    if write!=blocks.len(){return Err(Error::Unreachable);}
    // Every block must have a structural path to a legal terminal.
    // This rejects closed SCCs, but does not prove any path is taken.
    let mut can_exit=terminals;
    for _ in 0..MAX_BLOCKS {
        let old=can_exit;
        for (i,&pred) in predecessors[..blocks.len()].iter().enumerate(){
            if old&(1u64<<i)!=0 {can_exit|=pred;}
        }
        if can_exit==old{break;}
    }
    if can_exit.count_ones() as usize!=blocks.len(){return Err(Error::Edge);}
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
    fn fixed_point_requires_identical_loop_carried_state_and_legal_exit(){
        let lanes=[Lane{place:P,handle:H,copy:C}];
        let run=|blocks:&[Block<'_>]|verify_invariant_cycles(&lanes,blocks);
        let prefix=&FULL[..3];
        let guard=[Event::GuardCopy(C)];
        let release=&FULL[3..];
        assert_eq!(run(&[
            block(prefix,Exit::Jump(1)),block(&guard,Exit::Branch(2,3)),
            block(&[],Exit::Jump(1)),block(release,Exit::Return),
        ]),Ok(()));
        assert_eq!(run(&[
            block(prefix,Exit::Jump(1)),block(&guard,Exit::Branch(2,3)),
            block(release,Exit::Jump(1)),block(release,Exit::Return),
        ]),Err(Error::Join));
        assert_eq!(run(&[
            block(prefix,Exit::Jump(1)),block(&guard,Exit::Branch(2,3)),
            block(&[Event::Effect],Exit::Jump(1)),block(release,Exit::Return),
        ]),Err(Error::Lifetime));
        assert_eq!(run(&[
            block(prefix,Exit::Jump(1)),block(&guard,Exit::Branch(2,3)),
            block(&[],Exit::Jump(1)),block(&[],Exit::Return),
        ]),Err(Error::Lifetime));
        assert_eq!(run(&[block(&FULL,Exit::Jump(1)),block(&[],Exit::Jump(1))]),Err(Error::Edge));
        assert_eq!(run(&[block(&FULL,Exit::Jump(9))]),Err(Error::Edge));
        assert_eq!(run(&[block(&FULL,Exit::Return),block(&[],Exit::Return)]),Err(Error::Unreachable));
    }

    #[test]
    fn fixed_point_topology_matches_independent_reachability_oracle(){
        let lanes=[Lane{place:P,handle:H,copy:C}];
        let choices=[Exit::Return,Exit::Jump(1),Exit::Jump(2),Exit::Jump(3),
            Exit::Branch(1,2),Exit::Branch(1,3),Exit::Branch(2,3)];
        let mut tested=0;
        for &a in &choices {for &b in &choices {for &c in &choices {
            let exits=[Exit::Jump(1),a,b,c];
            let mut reach=[[false;4];4];
            for (i,&e) in exits.iter().enumerate(){
                reach[i][i]=true;
                match e {Exit::Jump(j)=>reach[i][j]=true,
                    Exit::Branch(j,k)=>{reach[i][j]=true;reach[i][k]=true;},_=>{}}
            }
            for k in 0..4 {for i in 0..4 {for j in 0..4 {
                reach[i][j]=reach[i][j]||(reach[i][k]&&reach[k][j]);
            }}}
            let expected=(0..4).all(|i|reach[0][i]&&(0..4).any(|j|reach[i][j]&&exits[j]==Exit::Return));
            let blocks=[block(&FULL,exits[0]),block(&[],a),block(&[],b),block(&[],c)];
            assert_eq!(verify_invariant_cycles(&lanes,&blocks).is_ok(),expected,"{exits:?}");
            tested+=1;
        }}}
        assert_eq!(tested,343);
    }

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

    const SECOND: Lane = Lane { place: Place(3), handle: Handle(4), copy: CopySlot(5) };
    const LANES: [Lane; 2] = [Lane { place: P, handle: H, copy: C }, SECOND];
    const B: [Event; 4] = [Event::Init(SECOND.place), Event::Acquire(SECOND.place, SECOND.handle),
        Event::Read(SECOND.handle, SECOND.copy), Event::Release(SECOND.handle)];

    #[test]
    fn all_two_lane_permutations_match_independent_order_oracle() {
        fn enumerate(order: &mut [usize; 8], at: usize, total: &mut usize, accepted: &mut usize) {
            if at == order.len() {
                let events = order.map(|i| if i < 4 { FULL[i] } else { B[i - 4] });
                let mut position = [0usize; 8];
                for (i, &id) in order.iter().enumerate() { position[id] = i; }
                // Independent oracle: each lane's four events retain relative order.
                let expected = position[..4].windows(2).all(|w| w[0] < w[1])
                    && position[4..].windows(2).all(|w| w[0] < w[1]);
                let actual = verify_many(&LANES, &[block(&events, Exit::Return)]).is_ok();
                assert_eq!(actual, expected, "{order:?}");
                *total += 1;
                *accepted += usize::from(actual);
                return;
            }
            for i in at..order.len() {
                order.swap(at, i);
                enumerate(order, at + 1, total, accepted);
                order.swap(at, i);
            }
        }
        let (mut total, mut accepted) = (0, 0);
        enumerate(&mut [0,1,2,3,4,5,6,7], 0, &mut total, &mut accepted);
        assert_eq!((total, accepted), (40_320, 70));
    }

    #[test]
    fn independent_lanes_reject_cross_identity_and_partial_release() {
        let prefix = [FULL[0], B[0], FULL[1], B[1], FULL[2], B[2]];
        let suffix = [FULL[3], B[3], Event::UseCopy(C), Event::UseCopy(SECOND.copy), Event::Effect];
        assert_eq!(verify_many(&LANES, &[
            block(&prefix, Exit::Branch(1,2)),
            block(&suffix[..2], Exit::Jump(3)),
            block(&[B[3], FULL[3]], Exit::Jump(3)),
            block(&suffix[2..], Exit::Return),
        ]), Ok(()));
        assert_eq!(verify_many(&LANES, &[
            block(&prefix, Exit::Branch(1,2)),
            block(&suffix[..2], Exit::Jump(3)),
            block(&suffix[..1], Exit::Jump(3)),
            block(&suffix[2..], Exit::Return),
        ]), Err(Error::Join));
        for bad in [
            Event::Acquire(P, SECOND.handle), Event::Read(H, SECOND.copy),
            Event::Release(Handle(99)), Event::UseCopy(C), Event::Effect,
        ] {
            let mut events = prefix.to_vec();
            events.push(bad);
            events.extend(suffix);
            assert_eq!(verify_many(&LANES, &[block(&events, Exit::Return)]), Err(Error::Lifetime));
        }
        for exit in [Exit::Return, Exit::Suspend, Exit::Unwind] {
            let mut events = prefix.to_vec();
            events.push(FULL[3]);
            assert_eq!(verify_many(&LANES, &[block(&events, exit)]), Err(Error::Lifetime));
        }
        for bad in [
            Lane { place: P, ..SECOND },
            Lane { handle: Handle(P.0), ..SECOND },
            Lane { copy: C, ..SECOND },
        ] {
            assert_eq!(verify_many(&[LANES[0],bad], &[block(&FULL, Exit::Return)]), Err(Error::Identity));
        }
        assert_eq!(verify_many(&[SECOND; 9], &[block(&FULL, Exit::Return)]), Err(Error::Budget));
    }

    #[test]
    fn equal_release_counts_are_not_equal_vector_states() {
        let prefix = [FULL[0], B[0], FULL[1], B[1], FULL[2], B[2]];
        assert_eq!(verify_many(&LANES, &[
            block(&prefix, Exit::Branch(1,2)),
            block(&[FULL[3]], Exit::Jump(3)),
            block(&[B[3]], Exit::Jump(3)),
            block(&[], Exit::Return),
        ]), Err(Error::Join));
        for event in [Event::UseCopy(C), Event::Effect] {
            let mut events = prefix.to_vec();
            events.extend([FULL[3], event, B[3]]);
            assert_eq!(verify_many(&LANES, &[block(&events, Exit::Return)]), Err(Error::Lifetime));
        }
    }

    #[test]
    fn exactly_eight_independent_lanes_and_full_identity_matrix() {
        let lanes: [Lane; MAX_LANES] = std::array::from_fn(|i| {
            let base = (3 * i) as u32;
            Lane { place: Place(base), handle: Handle(base+1), copy: CopySlot(base+2) }
        });
        let mut events = Vec::new();
        for lane in &lanes { events.push(Event::Init(lane.place)); }
        for lane in &lanes { events.push(Event::Acquire(lane.place,lane.handle)); }
        for lane in &lanes { events.push(Event::Read(lane.handle,lane.copy)); }
        for lane in lanes.iter().rev() { events.push(Event::Release(lane.handle)); }
        events.push(Event::Effect);
        assert_eq!(verify_many(&lanes, &[block(&events, Exit::Return)]), Ok(()));
        // Every unordered pair among 24 IDs, across roles and within lanes.
        for a in 0..MAX_LANES*3 {
            for b in a+1..MAX_LANES*3 {
                let mut bad = lanes;
                let alias = a as u32;
                match b % 3 {
                    0 => bad[b/3].place = Place(alias),
                    1 => bad[b/3].handle = Handle(alias),
                    _ => bad[b/3].copy = CopySlot(alias),
                }
                assert_eq!(verify_many(&bad, &[block(&events, Exit::Return)]), Err(Error::Identity));
            }
        }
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
