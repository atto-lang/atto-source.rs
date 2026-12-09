//! AOT-first static numeric probe registry and actor-owned fixed counter bank.
//!
//! Compiler/runtime policy reference only. Does not instrument executable guest
//! Wasm or authorize a runtime JIT. No heap, clock, logging or I/O on record().
pub const PROBE_IDS: [u32; 7] = [23, 24, 25, 26, 27, 28, 29];

#[inline]
pub const fn slot_for_probe(id: u32) -> Option<usize> {
    match id {
        23 => Some(0), 24 => Some(1), 25 => Some(2), 26 => Some(3),
        27 => Some(4), 28 => Some(5), 29 => Some(6),
        _ => None,
    }
}

#[inline]
pub fn should_sample(key: i64, every_n: i64) -> bool {
    if key < 0 || !(1..=65_536).contains(&every_n) {
        return false;
    }
    key % every_n == 0
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordOutcome {
    Disabled,
    Unsampled,
    UnknownProbe,
    Recorded,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct CounterObservation {
    pub count: u64,
    pub saturated: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PerfCounterBank {
    enabled: bool,
    counts: [u64; 7],
    saturated: [bool; 7],
}

impl PerfCounterBank {
    pub const fn new(enabled: bool) -> Self {
        Self { enabled, counts: [0; 7], saturated: [false; 7] }
    }

    /// O(1) actor-local counter hook: no clock reads, allocations, formatting,
    /// atomics, locks, I/O, runnable tasks, guest code or imports.
    /// A disabled sink must not sample or resolve the probe ID.
    /// Recorded means admitted, not necessarily a representable increment;
    /// consult observation for sticky saturation.
    pub fn record(&mut self, probe: u32, sample_key: i64, every_n: i64) -> RecordOutcome {
        if !self.enabled {
            return RecordOutcome::Disabled;
        }
        if !should_sample(sample_key, every_n) {
            return RecordOutcome::Unsampled;
        }
        let Some(slot) = slot_for_probe(probe) else {
            return RecordOutcome::UnknownProbe;
        };
        if self.counts[slot] == u64::MAX {
            self.saturated[slot] = true;
        } else {
            self.counts[slot] += 1;
        }
        RecordOutcome::Recorded
    }

    /// Exact until an admitted increment would exceed MAX. Sticky thereafter,
    /// including across disable/enable; a saturated value is only a lower bound.
    /// No conversion to artifact-local function call counts is implied.
    pub fn observation(&self, probe: u32) -> Option<CounterObservation> {
        slot_for_probe(probe).map(|slot| CounterObservation {
            count: self.counts[slot], saturated: self.saturated[slot],
        })
    }

    /// Legacy numeric projection; callers requiring exactness use observation.
    pub fn count(&self, probe: u32) -> Option<u64> {
        slot_for_probe(probe).map(|slot| self.counts[slot])
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_exact_and_no_renumbering() {
        assert_eq!(PROBE_IDS, [23, 24, 25, 26, 27, 28, 29]);
        for (slot, id) in PROBE_IDS.iter().copied().enumerate() {
            assert_eq!(slot_for_probe(id), Some(slot));
        }
        for id in [0, 1, 22, 30, u32::MAX] {
            assert_eq!(slot_for_probe(id), None);
        }
    }

    #[test]
    fn sample_guards_zero_negative_and_large_divisors() {
        for divisor in 1..=65_536i64 {
            assert_eq!(should_sample(i64::MAX, divisor),
                       i64::MAX % divisor == 0);
        }
        for (key, divisor) in [(-1, 1), (0, 0), (1, -1), (0, 65_537)] {
            assert!(!should_sample(key, divisor));
        }
        assert!(should_sample(42, 7));
        assert!(!should_sample(43, 7));
    }

    #[test]
    fn disabled_and_invalid_hooks_do_not_mutate_counters() {
        let mut b = PerfCounterBank::new(false);
        assert_eq!(b.record(23, 42, 1), RecordOutcome::Disabled);
        assert_eq!(b.count(23), Some(0));
        b.set_enabled(true);
        assert_eq!(b.record(23, 42, 0), RecordOutcome::Unsampled);
        assert_eq!(b.record(30, 42, 1), RecordOutcome::UnknownProbe);
        assert_eq!(b.record(23, 42, 1), RecordOutcome::Recorded);
        assert_eq!(b.count(23), Some(1));
        assert_eq!(b.count(24), Some(0));
        assert_eq!(b.count(30), None);
    }

    #[test]
    fn counter_saturates_without_wraparound_or_duplicate_hot_event() {
        let mut b = PerfCounterBank::new(true);
        b.counts[0] = u64::MAX - 1;
        assert_eq!(b.record(23, 42, 1), RecordOutcome::Recorded);
        assert_eq!(b.observation(23), Some(CounterObservation {count:u64::MAX,saturated:false}));
        b.set_enabled(false);
        assert_eq!(b.record(23,42,1),RecordOutcome::Disabled);
        b.set_enabled(true);
        assert_eq!(b.record(23,42,0),RecordOutcome::Unsampled);
        assert_eq!(b.record(30,42,1),RecordOutcome::UnknownProbe);
        assert_eq!(b.observation(23), Some(CounterObservation {count:u64::MAX,saturated:false}));
        assert_eq!(b.record(23, 42, 1), RecordOutcome::Recorded);
        assert_eq!(b.count(23), Some(u64::MAX));
        assert_eq!(b.observation(23), Some(CounterObservation {count:u64::MAX,saturated:true}));
        assert_eq!(b.observation(24), Some(CounterObservation {count:0,saturated:false}));
        assert_eq!(b.observation(30),None);
        b.set_enabled(false);
        b.set_enabled(true);
        assert_eq!(b.observation(23), Some(CounterObservation {count:u64::MAX,saturated:true}));
    }
}

/// Fixed-capacity owner-lane diagnostic span storage. This is a Rust
/// substrate, not compiler insertion, a distributed context or a Wasm ABI.
/// No heap, locks, waiting, export or user payloads in the recording path.
pub mod span_buffer {
    use super::{should_sample, slot_for_probe};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Token {
        owner_epoch: u64,
        slot: usize,
        serial: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Begin {
        Disabled, Unsampled, UnknownProbe, Full, Exhausted, Started(Token),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Outcome { Returned, Cancelled, Error }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Record {
        pub serial: u64,
        pub probe: u32,
        pub elapsed_ns: Option<u64>,
        pub outcome: Outcome,
    }


    /// Diagnostic-only candidate wire format, not OTLP or authorization.
    /// Integers are little-endian; no native Rust layout crosses the boundary.
    pub const BATCH_HEADER_BYTES: usize = 24;
    pub const RECORD_BYTES: usize = 24;
    pub const MAX_BATCH_RECORDS: usize = 1024;
    const MAGIC: &[u8; 4] = b"ATSP";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct BatchHeader {
        pub owner_epoch: u64,
        pub count: usize,
    }

    fn put_record(out: &mut [u8], r: Record) {
        out[..RECORD_BYTES].fill(0);
        out[0..8].copy_from_slice(&r.serial.to_le_bytes());
        out[8..12].copy_from_slice(&r.probe.to_le_bytes());
        out[12] = match r.outcome {
            Outcome::Returned => 1, Outcome::Cancelled => 2, Outcome::Error => 3,
        };
        if let Some(ns) = r.elapsed_ns {
            out[13] = 1;
            out[16..24].copy_from_slice(&ns.to_le_bytes());
        }
    }

    pub fn decode_record(bytes: &[u8]) -> Option<Record> {
        if bytes.len() != RECORD_BYTES { return None; }
        let serial = u64::from_le_bytes(bytes[0..8].try_into().ok()?);
        let probe = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
        if serial == 0 || slot_for_probe(probe).is_none()
            || bytes[14] != 0 || bytes[15] != 0 { return None; }
        let outcome = match bytes[12] {
            1 => Outcome::Returned, 2 => Outcome::Cancelled, 3 => Outcome::Error,
            _ => return None,
        };
        let ns = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        let elapsed_ns = match bytes[13] {
            0 if ns == 0 => None,
            1 => Some(ns),
            _ => return None,
        };
        Some(Record { serial, probe, elapsed_ns, outcome })
    }

    /// Validate complete framing and every record before export.
    /// Host must independently bind the batch to its trusted instance,
    /// tenant and artifact; owner_epoch is not authorization.
    pub fn validate_batch(bytes: &[u8]) -> Option<BatchHeader> {
        if bytes.len() < BATCH_HEADER_BYTES || &bytes[..4] != MAGIC
            || bytes[4..6] != 1u16.to_le_bytes()
            || bytes[6..8] != (RECORD_BYTES as u16).to_le_bytes()
            || bytes[12..16] != [0; 4] { return None; }
        let count = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
        let owner_epoch = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        if owner_epoch == 0 || count > MAX_BATCH_RECORDS
            || bytes.len() != BATCH_HEADER_BYTES + count * RECORD_BYTES {
            return None;
        }
        for record in bytes[BATCH_HEADER_BYTES..].chunks_exact(RECORD_BYTES) {
            decode_record(record)?;
        }
        Some(BatchHeader { owner_epoch, count })
    }


    /// Maximum serialized frame, including its header.
    pub const MAX_BATCH_BYTES: usize =
        BATCH_HEADER_BYTES + MAX_BATCH_RECORDS * RECORD_BYTES;

    /// Trusted host's reservation for one nonshared wasm32 memory instance.
    /// Not derived from guest arguments. Host must bind the reservation and
    /// expected epoch to the authenticated instance, artifact and tenant.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct GuestBatchRegion { start: u32, len: u32 }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum GuestBatchError {
        InvalidRegion, InvalidLength, OutsideRegion, OutsideMemory,
        InvalidFrame, WrongEpoch, OutputTooSmall,
    }

    impl GuestBatchRegion {
        pub fn new(start: u32, len: u32) -> Option<Self> {
            if (len as u64) < BATCH_HEADER_BYTES as u64
                || (len as u64) > MAX_BATCH_BYTES as u64
                || u64::from(start) + u64::from(len) > (1u64 << 32) {
                return None;
            }
            Some(Self { start, len })
        }

        /// Guest pointers are offsets, never native addresses. Widen before
        /// addition so an end exactly at 2^32 is not confused with wraparound.
        fn range(self, offset: u32, len: u32) -> Result<std::ops::Range<usize>, GuestBatchError> {
            if (len as u64) < BATCH_HEADER_BYTES as u64
                || (len as u64) > MAX_BATCH_BYTES as u64
                || (len as usize - BATCH_HEADER_BYTES) % RECORD_BYTES != 0 {
                return Err(GuestBatchError::InvalidLength);
            }
            let end = u64::from(offset) + u64::from(len);
            if offset < self.start || end > u64::from(self.start) + u64::from(self.len) {
                return Err(GuestBatchError::OutsideRegion);
            }
            let begin = usize::try_from(offset).map_err(|_| GuestBatchError::OutsideMemory)?;
            let end = usize::try_from(end).map_err(|_| GuestBatchError::OutsideMemory)?;
            Ok(begin..end)
        }

        /// Copy one validated diagnostic frame from a *stable immutable* view
        /// of a paused, nonshared guest memory into host-owned storage.
        /// All rejection paths leave output unchanged. No guest reentry,
        /// allocation, I/O, sink admission, or replay protection here.
        /// Do not manufacture this slice from concurrently writable memory.
        pub fn copy_batch(
            self, memory: &[u8], offset: u32, len: u32,
            expected_epoch: u64, output: &mut [u8],
        ) -> Result<BatchHeader, GuestBatchError> {
            if expected_epoch == 0 { return Err(GuestBatchError::InvalidRegion); }
            let range = self.range(offset, len)?;
            let frame = memory.get(range).ok_or(GuestBatchError::OutsideMemory)?;
            let header = validate_batch(frame).ok_or(GuestBatchError::InvalidFrame)?;
            if header.owner_epoch != expected_epoch { return Err(GuestBatchError::WrongEpoch); }
            let dst = output.get_mut(..frame.len()).ok_or(GuestBatchError::OutputTooSmall)?;
            dst.copy_from_slice(frame);
            Ok(header)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Finish { Recorded, Dropped, Stale }

    #[derive(Clone, Copy)]
    struct Live { serial: u64, probe: u32, started: u64 }

    /// Trusted runtime supplies an epoch unique across buffer lifetimes
    /// within the token's authority domain. Never reuse an epoch on reset.
    /// Caller serializes access and supplies a non-panicking monotonic clock.
    /// L and Q are independent hard bounds on live spans and queued records.
    pub struct SpanBuffer<const L: usize, const Q: usize> {
        owner_epoch: u64,
        enabled: bool,
        last: u64,
        live: [Option<Live>; L],
        queue: [Option<Record>; Q],
        head: usize,
        count: usize,
        dropped: u64,
        drop_saturated: bool,
    }

    impl<const L: usize, const Q: usize> SpanBuffer<L, Q> {
        pub fn new(owner_epoch: u64, enabled: bool) -> Option<Self> {
            if owner_epoch == 0 || !(1..=64).contains(&L)
                || !(1..=1024).contains(&Q) { return None; }
            Some(Self {
                owner_epoch, enabled, last: 0, live: [None; L],
                queue: [None; Q], head: 0, count: 0,
                dropped: 0, drop_saturated: false,
            })
        }
        pub fn set_enabled(&mut self, enabled: bool) { self.enabled = enabled; }
        pub fn queued(&self) -> usize { self.count }
        pub fn drops(&self) -> (u64, bool) { (self.dropped, self.drop_saturated) }
        fn lose(&mut self) {
            match self.dropped.checked_add(1) {
                Some(n) => self.dropped = n,
                None => self.drop_saturated = true,
            }
        }
        /// AOT specialization seam: a false const policy or disabled runtime
        /// mask skips site metadata evaluation as well as the clock. The
        /// compiler may inline and eliminate the false branch; no binary
        /// stripping or guest codegen claim follows from this API alone.
        #[inline]
        pub fn begin_static<const EMIT: bool>(
            &mut self, site: impl FnOnce() -> (u32, i64, i64),
            clock: impl FnOnce() -> u64,
        ) -> Begin {
            if !EMIT || !self.enabled { return Begin::Disabled; }
            let (probe, key, every_n) = site();
            self.begin(probe, key, every_n, clock)
        }
        /// No clock evaluation on disabled, unsampled, invalid or full paths.
        /// At most L inspected slots; bounded, not claimed constant-time.
        pub fn begin(&mut self, probe: u32, key: i64, every_n: i64,
                     clock: impl FnOnce() -> u64) -> Begin {
            if !self.enabled { return Begin::Disabled; }
            if !should_sample(key, every_n) { return Begin::Unsampled; }
            if slot_for_probe(probe).is_none() { return Begin::UnknownProbe; }
            let Some(serial) = self.last.checked_add(1) else {
                self.lose(); return Begin::Exhausted;
            };
            let Some(slot) = self.live.iter().position(Option::is_none) else {
                self.lose(); return Begin::Full;
            };
            let started = clock();
            self.last = serial;
            self.live[slot] = Some(Live { serial, probe, started });
            Begin::Started(Token { owner_epoch: self.owner_epoch, slot, serial })
        }
        /// Admission is latched at begin, never rechecked at finish.
        /// A full diagnostic queue retires the span and counts a drop.
        /// This is deliberately NOT the durable exporter retry contract.
        pub fn finish(&mut self, token: Token, outcome: Outcome,
                      clock: impl FnOnce() -> u64) -> Finish {
            if token.owner_epoch != self.owner_epoch { return Finish::Stale; }
            let Some(Some(live)) = self.live.get(token.slot).copied() else {
                return Finish::Stale;
            };
            if live.serial != token.serial { return Finish::Stale; }
            self.live[token.slot] = None;
            if self.count == Q {
                self.lose(); return Finish::Dropped;
            }
            let elapsed_ns = clock().checked_sub(live.started);
            let tail = (self.head + self.count) % Q;
            self.queue[tail] = Some(Record {
                serial: live.serial, probe: live.probe, elapsed_ns, outcome,
            });
            self.count += 1;
            Finish::Recorded
        }

        /// Direct bounded FIFO transfer to caller memory; no intermediate
        /// allocation. Insufficient space for one pending record changes
        /// neither the queue nor output. Return exact bytes used, not delivery.
        pub fn drain_wire(&mut self, output: &mut [u8]) -> Option<usize> {
            let capacity = output.len().checked_sub(BATCH_HEADER_BYTES)? / RECORD_BYTES;
            let n = self.count.min(capacity).min(MAX_BATCH_RECORDS);
            if n == 0 && self.count != 0 { return None; }
            let used = BATCH_HEADER_BYTES + n * RECORD_BYTES;
            output[..BATCH_HEADER_BYTES].fill(0);
            output[..4].copy_from_slice(MAGIC);
            output[4..6].copy_from_slice(&1u16.to_le_bytes());
            output[6..8].copy_from_slice(&(RECORD_BYTES as u16).to_le_bytes());
            output[8..12].copy_from_slice(&(n as u32).to_le_bytes());
            output[16..24].copy_from_slice(&self.owner_epoch.to_le_bytes());
            for item in output[BATCH_HEADER_BYTES..used].chunks_exact_mut(RECORD_BYTES) {
                let record = self.queue[self.head].take().expect("occupied FIFO slot");
                put_record(item, record);
                self.head = (self.head + 1) % Q;
            }
            self.count -= n;
            Some(used)
        }
        /// Transfer only a bounded FIFO prefix into caller-owned memory.
        /// No delivery guarantee: the independent sink owns transferred data.
        pub fn drain(&mut self, output: &mut [Option<Record>]) -> usize {
            let n = self.count.min(output.len());
            for item in &mut output[..n] {
                *item = self.queue[self.head].take();
                self.head = (self.head + 1) % Q;
            }
            self.count -= n;
            n
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn token(b: Begin) -> Token {
            match b { Begin::Started(t) => t, _ => panic!("expected live token") }
        }
        fn no_clock() -> u64 { panic!("unexpected clock evaluation") }

        #[test]
        fn disabled_and_rejected_paths_skip_clock() {
            assert!(SpanBuffer::<0, 2>::new(1, true).is_none());
            assert!(SpanBuffer::<65, 2>::new(1, true).is_none());
            assert!(SpanBuffer::<2, 0>::new(1, true).is_none());
            assert!(SpanBuffer::<2, 1025>::new(1, true).is_none());
            assert!(SpanBuffer::<2, 2>::new(0, true).is_none());
            let mut b = SpanBuffer::<1, 2>::new(1, false).unwrap();
            assert_eq!(b.begin(23, 1, 1, no_clock), Begin::Disabled);
            b.set_enabled(true);
            assert_eq!(b.begin(23, 1, 2, no_clock), Begin::Unsampled);
            assert_eq!(b.begin(0, 1, 1, no_clock), Begin::UnknownProbe);
            let t = token(b.begin(23, 1, 1, || 10));
            assert_eq!(b.begin(23, 1, 1, no_clock), Begin::Full);
            b.set_enabled(false);
            assert_eq!(b.finish(t, Outcome::Cancelled, || 20), Finish::Recorded);
            assert_eq!(b.finish(t, Outcome::Returned, no_clock), Finish::Stale);
            let mut out = [None; 1];
            assert_eq!(b.drain(&mut out), 1);
            assert_eq!(out[0].unwrap().elapsed_ns, Some(10));
            assert_eq!(out[0].unwrap().outcome, Outcome::Cancelled);
            assert_eq!(b.drops(), (1, false));
        }

        #[test]
        fn const_off_and_runtime_off_skip_metadata_and_clock() {
            let mut b = SpanBuffer::<1, 1>::new(1, true).unwrap();
            assert_eq!(b.begin_static::<false>(|| panic!("site evaluated"), no_clock),
                       Begin::Disabled);
            b.set_enabled(false);
            assert_eq!(b.begin_static::<true>(|| panic!("site evaluated"), no_clock),
                       Begin::Disabled);
            b.set_enabled(true);
            let t = token(b.begin_static::<true>(|| (23, 0, 1), || 5));
            assert_eq!(b.finish(t, Outcome::Returned, || 6), Finish::Recorded);
        }

        #[test]
        fn fifo_wrap_full_drop_and_stale_slot() {
            let mut b = SpanBuffer::<1, 2>::new(1, true).unwrap();
            let first = token(b.begin(23, 0, 1, || 10));
            assert_eq!(b.finish(first, Outcome::Returned, || 9), Finish::Recorded);
            let second = token(b.begin(24, 0, 1, || 0));
            assert_eq!(b.finish(first, Outcome::Error, no_clock), Finish::Stale);
            assert_eq!(b.finish(second, Outcome::Error, || 5), Finish::Recorded);
            let third = token(b.begin(25, 0, 1, || 0));
            assert_eq!(b.finish(third, Outcome::Returned, no_clock), Finish::Dropped);
            assert_eq!(b.finish(third, Outcome::Returned, no_clock), Finish::Stale);
            let mut out = [None; 1];
            assert_eq!(b.drain(&mut []), 0);
            assert_eq!(b.drain(&mut out), 1);
            assert_eq!(out[0].unwrap().serial, first.serial);
            assert_eq!(out[0].unwrap().elapsed_ns, None);
            let fourth = token(b.begin(26, 0, 1, || 0));
            assert_eq!(b.finish(fourth, Outcome::Returned, || 1), Finish::Recorded);
            let mut batch = [None; 3];
            assert_eq!(b.drain(&mut batch), 2);
            assert_eq!(batch[0].unwrap().serial, second.serial);
            assert_eq!(batch[1].unwrap().serial, fourth.serial);
            assert!(batch[2].is_none());
            assert_eq!(b.queued(), 0);
            assert_eq!(b.drops(), (1, false));
        }

        #[test]
        fn foreign_epoch_and_counter_exhaustion() {
            let mut a = SpanBuffer::<1, 1>::new(10, true).unwrap();
            let mut b = SpanBuffer::<1, 1>::new(11, true).unwrap();
            let x = token(a.begin(23, 0, 1, || 0));
            let y = token(b.begin(23, 0, 1, || 0));
            assert_eq!(b.finish(x, Outcome::Returned, no_clock), Finish::Stale);
            assert_eq!(b.finish(y, Outcome::Returned, || 1), Finish::Recorded);
            a.last = u64::MAX - 1;
            assert_eq!(a.finish(x, Outcome::Returned, || 1), Finish::Recorded);
            let last = token(a.begin(23, 0, 1, || 0));
            assert_eq!(last.serial, u64::MAX);
            assert_eq!(a.finish(last, Outcome::Returned, no_clock), Finish::Dropped);
            a.dropped = u64::MAX - 1;
            assert_eq!(a.begin(23, 0, 1, no_clock), Begin::Exhausted);
            assert_eq!(a.drops(), (u64::MAX, false));
            assert_eq!(a.begin(23, 0, 1, no_clock), Begin::Exhausted);
            assert_eq!(a.drops(), (u64::MAX, true));
        }


        #[test]
        fn wire_partial_drain_and_canonical_record() {
            let mut b = SpanBuffer::<2, 2>::new(7, true).unwrap();
            let a = token(b.begin(23, 0, 1, || 5));
            let c = token(b.begin(24, 0, 1, || 5));
            assert_eq!(b.finish(c, Outcome::Cancelled, || 5), Finish::Recorded);
            assert_eq!(b.finish(a, Outcome::Error, || 4), Finish::Recorded);
            for len in 0..48 {
                let mut short = [0xA5; 48];
                assert_eq!(b.drain_wire(&mut short[..len]), None);
                assert_eq!(short, [0xA5; 48]);
                assert_eq!(b.queued(), 2);
            }
            let mut buf = [0xA5; 49];
            assert_eq!(b.drain_wire(&mut buf), Some(48));
            assert_eq!(buf[48], 0xA5);
            assert_eq!(validate_batch(&buf[..48]), Some(BatchHeader { owner_epoch: 7, count: 1 }));
            assert_eq!(decode_record(&buf[24..48]), Some(Record {
                serial: c.serial, probe: 24, elapsed_ns: Some(0), outcome: Outcome::Cancelled,
            }));
            assert_eq!(b.drain_wire(&mut buf), Some(48));
            assert_eq!(decode_record(&buf[24..48]), Some(Record {
                serial: a.serial, probe: 23, elapsed_ns: None, outcome: Outcome::Error,
            }));
            assert_eq!(b.drain_wire(&mut buf), Some(24));
            assert_eq!(validate_batch(&buf[..24]), Some(BatchHeader { owner_epoch: 7, count: 0 }));
        }

        #[test]
        fn wire_validation_rejects_noncanonical_and_truncated_data() {
            let mut b = SpanBuffer::<1, 1>::new(7, true).unwrap();
            let t = token(b.begin(23, 0, 1, || 2));
            b.finish(t, Outcome::Returned, || 1);
            let mut good = [0; 48];
            assert_eq!(b.drain_wire(&mut good), Some(48));
            assert!(validate_batch(&good).is_some());
            for len in 0..48 { assert!(validate_batch(&good[..len]).is_none()); }
            for (offset, value) in [(0, 0), (4, 2), (6, 25), (8, 2),
                (12, 1), (16, 0), (24, 0), (32, 0), (36, 4),
                (37, 2), (38, 1), (39, 1), (40, 1)] {
                let mut bad = good;
                bad[offset] = value;
                assert!(validate_batch(&bad).is_none(), "offset {offset}");
            }
            let mut long = [0; 49];
            long[..48].copy_from_slice(&good);
            assert!(validate_batch(&long).is_none());
        }


        #[test]
        fn golden_wire_and_host_copy() {
            // Independently specified bytes, not produced by the decoder.
            const GOLDEN: [u8; 48] = [
                0x41,0x54,0x53,0x50, 1,0,24,0, 1,0,0,0, 0,0,0,0,
                7,0,0,0,0,0,0,0,
                1,0,0,0,0,0,0,0, 23,0,0,0, 2,1,0,0,
                0x08,0x07,0x06,0x05,0x04,0x03,0x02,0x01,
            ];
            let mut b = SpanBuffer::<1, 1>::new(7, true).unwrap();
            let t = token(b.begin(23, 0, 1, || 0));
            assert_eq!(b.finish(t, Outcome::Cancelled, || 0x0102030405060708), Finish::Recorded);
            let mut memory = [0xA5; 128];
            assert_eq!(b.drain_wire(&mut memory[32..80]), Some(48));
            assert_eq!(&memory[32..80], &GOLDEN);
            let region = GuestBatchRegion::new(24, 64).unwrap();
            let mut output = [0xCC; 64];
            assert_eq!(region.copy_batch(&memory, 32, 48, 7, &mut output),
                       Ok(BatchHeader { owner_epoch: 7, count: 1 }));
            assert_eq!(&output[..48], &GOLDEN);
            assert_eq!(&output[48..], &[0xCC; 16]);
            memory[32] = 0;
            assert_eq!(&output[..48], &GOLDEN); // independent host ownership
        }

        // Independent interval-subtraction oracle. Exercise the actual range
        // helper at wasm32 limits; on a 32-bit host the exclusive 2^32 end
        // cannot be represented in usize and is deliberately rejected.
        #[test]
        fn wasm32_reservation_range_boundary_matrix() {
            let address_end = 1u64 << 32;
            let max = MAX_BATCH_BYTES as u64;
            let starts = [0, 1, 23, 24, 4096, address_end - max - 1,
                address_end - max, address_end - max + 1, address_end - 48,
                address_end - 24, address_end - 23, address_end - 1];
            let lengths = [0, 1, 23, 24, 25, 47, 48, 49, max - 1, max,
                max + 1, address_end - 1];
            for start in starts {
                for size in lengths {
                    let valid_region = (24..=max).contains(&size)
                        && size <= address_end - start;
                    let region = GuestBatchRegion::new(start as u32, size as u32);
                    assert_eq!(region.is_some(), valid_region);
                    if let Some(region) = region {
                        let end = start + size;
                        let offsets = [0, 1, start.saturating_sub(1), start,
                            start + 1, end.saturating_sub(49), end.saturating_sub(48),
                            end.saturating_sub(24), end.saturating_sub(23),
                            end, address_end - 1];
                        for offset in offsets.into_iter().filter(|&o| o < address_end) {
                            for len in lengths {
                                let in_frame = (24..=max).step_by(24).any(|n| n == len);
                                let expected = in_frame && offset >= start && offset < end
                                    && len <= end - offset
                                    && usize::try_from(offset + len).is_ok();
                                let actual = region.range(offset as u32, len as u32);
                                assert_eq!(actual.is_ok(), expected,
                                    "start={start} size={size} offset={offset} len={len}");
                                if let Ok(range) = actual {
                                    assert_eq!(range.start as u64, offset);
                                    assert_eq!(range.end as u64, offset + len);
                                }
                            }
                        }
                    }
                }
            }
        }

        #[test]
        fn guest_copy_rejection_is_atomic() {
            let mut b = SpanBuffer::<1, 1>::new(7, true).unwrap();
            let t = token(b.begin(23, 0, 1, || 0));
            b.finish(t, Outcome::Returned, || 1);
            let mut memory = [0; 128];
            b.drain_wire(&mut memory[32..80]).unwrap();
            let region = GuestBatchRegion::new(32, 48).unwrap();
            let mut out = [0xA5; 48];
            use GuestBatchError::*;
            for (offset, len, epoch, expected) in [
                (32, 48, 0, InvalidRegion),
                (32, 23, 7, InvalidLength), (32, 47, 7, InvalidLength),
                (32, u32::MAX, 7, InvalidLength),
                (31, 48, 7, OutsideRegion), (33, 48, 7, OutsideRegion),
                (u32::MAX, 48, 7, OutsideRegion), (32, 48, 8, WrongEpoch),
            ] {
                assert_eq!(region.copy_batch(&memory, offset, len, epoch, &mut out), Err(expected));
                assert_eq!(out, [0xA5; 48]);
            }
            assert_eq!(region.copy_batch(&memory[..79], 32, 48, 7, &mut out), Err(OutsideMemory));
            assert_eq!(region.copy_batch(&memory, 32, 48, 7, &mut out[..47]), Err(OutputTooSmall));
            memory[32] = 0;
            assert_eq!(region.copy_batch(&memory, 32, 48, 7, &mut out), Err(InvalidFrame));
            assert_eq!(out, [0xA5; 48]);
            assert!(GuestBatchRegion::new(u32::MAX - 23, 24).is_some());
            assert!(GuestBatchRegion::new(u32::MAX - 22, 24).is_none());
            assert!(GuestBatchRegion::new(0, MAX_BATCH_BYTES as u32 + 1).is_none());
        }

        #[test]
        fn long_wraparound_against_fifo_oracle() {
            use std::collections::VecDeque;
            let mut b = SpanBuffer::<4, 7>::new(9, true).unwrap();
            let mut expected = VecDeque::new();
            let mut drops = 0;
            for i in 0..4096u64 {
                let t = token(b.begin(23, 0, 1, || i));
                let result = b.finish(t, Outcome::Returned, || i + 1);
                if expected.len() == 7 {
                    assert_eq!(result, Finish::Dropped);
                    drops += 1;
                } else {
                    assert_eq!(result, Finish::Recorded);
                    expected.push_back(t.serial);
                }
                if i % 3 == 0 {
                    let mut out = [None; 2];
                    let n = b.drain(&mut out);
                    for record in &out[..n] {
                        let record = record.unwrap();
                        assert_eq!(Some(record.serial), expected.pop_front());
                        assert_eq!(record.elapsed_ns, Some(1));
                    }
                }
                assert_eq!(b.queued(), expected.len());
                assert_eq!(b.drops(), (drops, false));
            }
            let mut out = [None; 7];
            let n = b.drain(&mut out);
            assert_eq!(n, expected.len());
            for record in &out[..n] {
                assert_eq!(Some(record.unwrap().serial), expected.pop_front());
            }
            assert!(expected.is_empty());
        }
    }
}
