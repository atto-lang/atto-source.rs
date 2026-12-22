//! Typed AI inference: bounded, allocation-free structured decoding.
//!
//! Faithful Rust port of the Forge reference decoder
//! (`atto-source.forge/include/atto/ai/typed_decode_v1.hpp`, PR #1322).
//! The decode and request paths use only fixed-size arrays: no heap
//! allocation, no recursion, and a failed decode leaves the output record
//! unchanged. This module is the Rust reference implementation; Forge, JS
//! and Java backends are checked against it, not the other way round.
//!
//! Assurance levels follow `atto-spec` `language/typed-ai-inference-v1.md`:
//! raw bytes decode to a [`Predicted`] value; [`validate`] binds a
//! predicate to the exact immutable record to produce a [`Validated`].
//! `Verified` and `Proven` are evidence-bound and have no constructor in
//! this crate yet. No implicit assurance escalation is possible: the only
//! way to obtain a `Validated` is through [`validate`].
//!
//! Limits (shared with the spec, JS host and Forge decoder):
//! 32 fields, 1 KiB strings, 16 KiB input, 128 chunks, 8 attempts, 60 s.

pub const MAX_FIELDS: usize = 32;
pub const MAX_STRING: usize = 1024;
pub const MAX_INPUT: usize = 16_384;
pub const MAX_CHUNKS: usize = 128;
pub const MAX_ATTEMPTS: usize = 8;
pub const MAX_DEADLINE: u64 = 60_000;
pub const MAX_NAME: usize = 64;

/// Field kinds admitted by the v1 decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Integer,
    Boolean,
    String,
}

/// Decode / request outcome. Mirrors the Forge `Status` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Schema,
    Syntax,
    Field,
    Type,
    Range,
    Unicode,
    Budget,
    Stale,
    Terminal,
}

/// Request lifecycle phase. Mirrors the Forge `Phase` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Open,
    Committed,
    Cancelled,
    TimedOut,
    Failed,
}

/// One schema field: a lowercase snake_case name and its kind.
#[derive(Debug, Clone, Copy)]
pub struct Field<'a> {
    pub name: &'a str,
    pub kind: Kind,
}

/// One decoded value. Strings are stored as raw UTF-8 bytes in a fixed
/// buffer; use [`Value::string_bytes`] to read them.
#[derive(Debug, Clone)]
pub struct Value {
    pub kind: Kind,
    pub integer: i64,
    pub boolean: bool,
    pub string: [u8; MAX_STRING],
    pub length: usize,
}

impl Default for Value {
    fn default() -> Self {
        Value {
            kind: Kind::Integer,
            integer: 0,
            boolean: false,
            string: [0; MAX_STRING],
            length: 0,
        }
    }
}

impl Value {
    pub fn string_bytes(&self) -> &[u8] {
        &self.string[..self.length]
    }
}

/// A decoded record: one [`Value`] per plan field, in plan order.
#[derive(Debug, Clone)]
pub struct Record {
    pub values: [Value; MAX_FIELDS],
    pub count: usize,
    pub repaired: bool,
}

impl Default for Record {
    fn default() -> Self {
        Record {
            values: std::array::from_fn(|_| Value::default()),
            count: 0,
            repaired: false,
        }
    }
}

/// A validated schema plan. Names are copied into fixed storage at
/// construction, so later mutation of the source strings cannot change
/// the plan. An invalid plan (empty, too many fields, bad name, duplicate)
/// has `count() == 0` and every decode against it returns
/// [`Status::Schema`].
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    names: [[u8; MAX_NAME]; MAX_FIELDS],
    lengths: [usize; MAX_FIELDS],
    kinds: [Kind; MAX_FIELDS],
    count: usize,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            names: [[0; MAX_NAME]; MAX_FIELDS],
            lengths: [0; MAX_FIELDS],
            kinds: [Kind::Integer; MAX_FIELDS],
            count: 0,
        }
    }
}

impl Plan {
    pub fn new(fields: &[Field<'_>]) -> Self {
        let mut plan = Plan::default();
        if fields.is_empty() || fields.len() > MAX_FIELDS {
            return plan;
        }
        for (i, field) in fields.iter().enumerate() {
            let name = field.name.as_bytes();
            if name.is_empty() || name.len() > MAX_NAME || !name[0].is_ascii_lowercase() {
                return Plan::default();
            }
            if !name.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_') {
                return Plan::default();
            }
            if (0..i).any(|j| plan.name_bytes(j) == name) {
                return Plan::default();
            }
            plan.names[i][..name.len()].copy_from_slice(name);
            plan.lengths[i] = name.len();
            plan.kinds[i] = field.kind;
        }
        plan.count = fields.len();
        plan
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn name_bytes(&self, i: usize) -> &[u8] {
        if i < MAX_FIELDS {
            &self.names[i][..self.lengths[i]]
        } else {
            &[]
        }
    }

    pub fn kind(&self, i: usize) -> Kind {
        if i < MAX_FIELDS {
            self.kinds[i]
        } else {
            Kind::Integer
        }
    }
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
    error: Status,
}

impl Parser<'_> {
    fn peek(&self) -> u8 {
        if self.pos < self.input.len() {
            self.input[self.pos]
        } else {
            0
        }
    }

    fn ws(&mut self) {
        while self.pos < self.input.len() && matches!(self.peek(), b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn take(&mut self, c: u8) -> bool {
        self.ws();
        if self.pos == self.input.len() || self.peek() != c {
            return false;
        }
        self.pos += 1;
        true
    }

    fn fail(&mut self, status: Status) -> bool {
        self.error = status;
        false
    }

    fn emit(&mut self, cp: u32, value: &mut Value) -> bool {
        if cp > 0x10_ffff || (0xd800..=0xdfff).contains(&cp) {
            return self.fail(Status::Unicode);
        }
        let n = if cp < 0x80 {
            1
        } else if cp < 0x800 {
            2
        } else if cp < 0x10_000 {
            3
        } else {
            4
        };
        if n > value.string.len() - value.length {
            return self.fail(Status::Budget);
        }
        let mut len = value.length;
        let mut push = |b: u32| {
            value.string[len] = b as u8;
            len += 1;
        };
        if n == 1 {
            push(cp);
        } else {
            push(
                (if n == 2 {
                    0xc0
                } else if n == 3 {
                    0xe0
                } else {
                    0xf0
                }) | (cp >> (6 * (n - 1))),
            );
            for i in (1..n).rev() {
                push(0x80 | ((cp >> (6 * (i - 1))) & 0x3f));
            }
        }
        value.length = len;
        true
    }

    fn hex4(&mut self, out: &mut u32) -> bool {
        *out = 0;
        for _ in 0..4 {
            if self.pos == self.input.len() {
                return self.fail(Status::Syntax);
            }
            let c = self.input[self.pos];
            self.pos += 1;
            let d = if c.is_ascii_digit() {
                (c - b'0') as u32
            } else if (b'a'..=b'f').contains(&c) {
                (c - b'a' + 10) as u32
            } else if (b'A'..=b'F').contains(&c) {
                (c - b'A' + 10) as u32
            } else {
                return self.fail(Status::Syntax);
            };
            *out = (*out << 4) | d;
        }
        true
    }

    fn string(&mut self, value: &mut Value) -> bool {
        if !self.take(b'"') {
            return self.fail(Status::Type);
        }
        while self.pos < self.input.len() {
            let c = self.input[self.pos] as u32;
            self.pos += 1;
            if c == b'"' as u32 {
                return true;
            }
            if c < 0x20 {
                return self.fail(Status::Syntax);
            }
            let mut cp = c;
            if c == b'\\' as u32 {
                if self.pos == self.input.len() {
                    return self.fail(Status::Syntax);
                }
                let esc = self.input[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => cp = b'"' as u32,
                    b'\\' => cp = b'\\' as u32,
                    b'/' => cp = b'/' as u32,
                    b'b' => cp = 8,
                    b'f' => cp = 12,
                    b'n' => cp = 10,
                    b'r' => cp = 13,
                    b't' => cp = 9,
                    b'u' => {
                        if !self.hex4(&mut cp) {
                            return false;
                        }
                        if (0xd800..=0xdbff).contains(&cp) {
                            if self.input.len() - self.pos < 2 || self.input[self.pos] != b'\\' || self.input[self.pos + 1] != b'u' {
                                return self.fail(Status::Unicode);
                            }
                            self.pos += 2;
                            let mut lo = 0;
                            if !self.hex4(&mut lo) {
                                return false;
                            }
                            if !(0xdc00..=0xdfff).contains(&lo) {
                                return self.fail(Status::Unicode);
                            }
                            cp = 0x10_000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
                        }
                    }
                    _ => return self.fail(Status::Syntax),
                }
            } else if c >= 0x80 {
                let n = if (0xc2..=0xdf).contains(&c) {
                    2
                } else if (0xe0..=0xef).contains(&c) {
                    3
                } else if (0xf0..=0xf4).contains(&c) {
                    4
                } else {
                    0
                };
                if n == 0 || self.input.len() - self.pos < (n - 1) as usize {
                    return self.fail(Status::Unicode);
                }
                cp = c & if n == 2 {
                    0x1f
                } else if n == 3 {
                    0x0f
                } else {
                    0x07
                };
                for _ in 1..n {
                    let b = self.input[self.pos];
                    self.pos += 1;
                    if (b & 0xc0) != 0x80 {
                        return self.fail(Status::Unicode);
                    }
                    cp = (cp << 6) | ((b & 0x3f) as u32);
                }
                let min = if n == 2 {
                    0x80
                } else if n == 3 {
                    0x800
                } else {
                    0x10_000
                };
                if cp < min {
                    return self.fail(Status::Unicode);
                }
            }
            if !self.emit(cp, value) {
                return false;
            }
        }
        self.fail(Status::Syntax)
    }

    fn integer(&mut self, value: &mut Value) -> bool {
        self.ws();
        let neg = self.peek() == b'-';
        if neg {
            self.pos += 1;
        }
        if !self.peek().is_ascii_digit() {
            return self.fail(Status::Type);
        }
        let begin = self.pos;
        let mut n: u64 = 0;
        let bound = i64::MAX as u64 + u64::from(neg);
        while self.peek().is_ascii_digit() {
            let d = (self.peek() - b'0') as u64;
            if n > (bound - d) / 10 {
                return self.fail(Status::Range);
            }
            n = n * 10 + d;
            self.pos += 1;
        }
        if self.pos - begin > 1 && self.input[begin] == b'0' {
            return self.fail(Status::Syntax);
        }
        value.integer = if neg {
            if n == bound {
                i64::MIN
            } else {
                -(n as i64)
            }
        } else {
            n as i64
        };
        true
    }

    fn boolean(&mut self, value: &mut Value) -> bool {
        self.ws();
        if self.input.get(self.pos..).is_some_and(|rest| rest.starts_with(b"true")) {
            value.boolean = true;
            self.pos += 4;
            return true;
        }
        if self.input.get(self.pos..).is_some_and(|rest| rest.starts_with(b"false")) {
            value.boolean = false;
            self.pos += 5;
            return true;
        }
        self.fail(Status::Type)
    }
}

/// Strictly decode one JSON object against `plan`. With `recover`, a
/// single trailing comma before `}` is repaired (and `repaired` is set);
/// every other deviation fails. On failure `output` is left unchanged.
pub fn decode(input: &[u8], plan: &Plan, recover: bool, output: &mut Record) -> Status {
    if input.len() > MAX_INPUT {
        return Status::Budget;
    }
    let count = plan.count();
    if count == 0 {
        return Status::Schema;
    }
    let mut parser = Parser {
        input,
        pos: 0,
        error: Status::Ok,
    };
    let mut staged = Record {
        count,
        ..Record::default()
    };
    let mut seen: u32 = 0;
    if !parser.take(b'{') {
        return Status::Syntax;
    }
    loop {
        let mut key = Value::default();
        if !parser.string(&mut key) {
            return parser.error;
        }
        let mut i = 0;
        while i < count && plan.name_bytes(i) != key.string_bytes() {
            i += 1;
        }
        if i == count || i >= MAX_FIELDS {
            return Status::Field;
        }
        let mask = 1u32 << i;
        if seen & mask != 0 {
            return Status::Field;
        }
        if !parser.take(b':') {
            return Status::Syntax;
        }
        let value = &mut staged.values[i];
        value.kind = plan.kind(i);
        let parsed = match value.kind {
            Kind::Integer => parser.integer(value),
            Kind::Boolean => parser.boolean(value),
            Kind::String => parser.string(value),
        };
        if !parsed {
            return parser.error;
        }
        seen |= mask;
        if parser.take(b'}') {
            break;
        }
        if !parser.take(b',') {
            return Status::Syntax;
        }
        if recover && parser.take(b'}') {
            staged.repaired = true;
            break;
        }
    }
    parser.ws();
    if parser.pos != input.len() {
        return Status::Syntax;
    }
    let expected = if count == MAX_FIELDS { u32::MAX } else { (1u32 << count) - 1 };
    if seen != expected {
        return Status::Field;
    }
    *output = staged;
    Status::Ok
}

/// One bounded inference request: a fixed buffer fed by chunks, with an
/// epoch, deadline, byte/chunk/attempt budgets and a terminal phase.
/// Mirrors the Forge `Request`. `used` and chunk count are *not* reset by
/// [`Request::retry`]: fallback does not replenish byte credit.
pub struct Request {
    plan: Plan,
    recover: bool,
    buffer: [u8; MAX_INPUT],
    size: usize,
    used: usize,
    chunks: usize,
    byte_limit: usize,
    chunk_limit: usize,
    epoch: u64,
    deadline: u64,
    attempts: usize,
    attempt_limit: usize,
    phase: Phase,
}

impl Request {
    pub fn new(plan: &Plan, recover: bool, byte_limit: usize, chunk_limit: usize, attempt_limit: usize, deadline: u64) -> Self {
        let mut request = Request {
            plan: *plan,
            recover,
            buffer: [0; MAX_INPUT],
            size: 0,
            used: 0,
            chunks: 0,
            byte_limit,
            chunk_limit,
            epoch: 1,
            deadline,
            attempts: 1,
            attempt_limit,
            phase: Phase::Open,
        };
        if plan.count() == 0
            || byte_limit == 0
            || byte_limit > MAX_INPUT
            || chunk_limit == 0
            || chunk_limit > MAX_CHUNKS
            || attempt_limit == 0
            || attempt_limit > MAX_ATTEMPTS
            || deadline == 0
        {
            request.phase = Phase::Failed;
        }
        request
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn chunks(&self) -> usize {
        self.chunks
    }

    pub fn buffered(&self) -> usize {
        self.size
    }

    fn clear(&mut self) {
        for i in 0..self.size {
            self.buffer[i] = 0;
        }
        self.size = 0;
    }

    fn terminate(&mut self, phase: Phase) {
        self.clear();
        self.phase = phase;
    }

    fn admit(&mut self, epoch: u64, now: u64) -> Status {
        if epoch != self.epoch {
            return Status::Stale;
        }
        if self.phase != Phase::Open {
            return Status::Terminal;
        }
        if now >= self.deadline {
            self.terminate(Phase::TimedOut);
            return Status::Terminal;
        }
        Status::Ok
    }

    pub fn append(&mut self, epoch: u64, now: u64, bytes: &[u8]) -> Status {
        let admitted = self.admit(epoch, now);
        if admitted != Status::Ok {
            return admitted;
        }
        if bytes.is_empty() || self.chunks == self.chunk_limit || bytes.len() > self.byte_limit.saturating_sub(self.used) {
            self.terminate(Phase::Failed);
            return Status::Budget;
        }
        self.buffer[self.size..self.size + bytes.len()].copy_from_slice(bytes);
        self.size += bytes.len();
        self.chunks += 1;
        self.used += bytes.len();
        Status::Ok
    }

    pub fn retry(&mut self, epoch: u64, now: u64) -> Status {
        let admitted = self.admit(epoch, now);
        if admitted != Status::Ok {
            return admitted;
        }
        if self.attempts == self.attempt_limit || self.used == self.byte_limit || self.chunks == self.chunk_limit {
            self.terminate(Phase::Failed);
            return Status::Budget;
        }
        self.clear();
        self.attempts += 1;
        self.epoch += 1;
        Status::Ok
    }

    pub fn cancel(&mut self, epoch: u64) -> Status {
        if epoch != self.epoch {
            return Status::Stale;
        }
        if self.phase != Phase::Open {
            return Status::Terminal;
        }
        self.terminate(Phase::Cancelled);
        Status::Ok
    }

    pub fn finish(&mut self, epoch: u64, now: u64, output: &mut Record) -> Status {
        let admitted = self.admit(epoch, now);
        if admitted != Status::Ok {
            return admitted;
        }
        let result = decode(&self.buffer[..self.size], &self.plan, self.recover, output);
        self.terminate(if result == Status::Ok { Phase::Committed } else { Phase::Failed });
        result
    }
}

// ---------------------------------------------------------------------------
// Host layer: fake providers, streaming, cancellation, assurance.
// ---------------------------------------------------------------------------

/// Host-side policy bounds. Validated against the same limits as
/// [`Request::new`]; an invalid policy is rejected up front.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub byte_limit: usize,
    pub chunk_limit: usize,
    pub attempts: usize,
    pub deadline: u64,
}

impl Policy {
    pub fn new(byte_limit: usize, chunk_limit: usize, attempts: usize, deadline: u64) -> Result<Self, Status> {
        if byte_limit == 0
            || byte_limit > MAX_INPUT
            || chunk_limit == 0
            || chunk_limit > MAX_CHUNKS
            || attempts == 0
            || attempts > MAX_ATTEMPTS
            || deadline == 0
        {
            return Err(Status::Schema);
        }
        Ok(Policy {
            byte_limit,
            chunk_limit,
            attempts,
            deadline,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderError {
    Failed,
    Stalled,
}

/// Deterministic scripted provider for tests and replay. Chunks are
/// returned in order; `fail_at` makes one chunk fail, `stalled` never
/// yields. [`FakeProvider::reset`] restarts from the first chunk (used
/// after a retry; byte credit is *not* replenished).
#[derive(Debug, Clone)]
pub struct FakeProvider {
    chunks: Vec<Vec<u8>>,
    index: usize,
    fail_at: Option<usize>,
    failed_once: bool,
    stall: bool,
}

impl FakeProvider {
    pub fn new(chunks: Vec<Vec<u8>>) -> Self {
        FakeProvider {
            chunks,
            index: 0,
            fail_at: None,
            failed_once: false,
            stall: false,
        }
    }

    /// Fail the chunk at `index` once (a transient provider error), then
    /// serve it normally on the next pass after a retry.
    pub fn failing_at(mut self, index: usize) -> Self {
        self.fail_at = Some(index);
        self
    }

    pub fn stalled(mut self) -> Self {
        self.stall = true;
        self
    }

    pub fn reset(&mut self) {
        self.index = 0;
    }

    pub fn next_chunk(&mut self) -> Option<Result<Vec<u8>, ProviderError>> {
        if self.stall {
            return Some(Err(ProviderError::Stalled));
        }
        if self.fail_at == Some(self.index) && !self.failed_once {
            self.failed_once = true;
            self.index += 1;
            return Some(Err(ProviderError::Failed));
        }
        let chunk = self.chunks.get(self.index)?.clone();
        self.index += 1;
        Some(Ok(chunk))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferError {
    Status(Status),
    Cancelled,
    Provider(ProviderError),
}

/// A successfully decoded, schema-admissible value. The lowest assurance
/// level: no predicate has been checked yet.
#[derive(Debug, Clone)]
pub struct Predicted {
    record: Record,
}

impl Predicted {
    /// Wrap a record already decoded by [`Request::finish`]. This is the
    /// lowest assurance level; escalation still requires [`validate`].
    pub fn from_record(record: Record) -> Self {
        Predicted { record }
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn into_record(self) -> Record {
        self.record
    }
}

/// A predicate-checked value. The only constructor is [`validate`], which
/// binds the predicate to the exact immutable record; there is no way to
/// escalate assurance by re-labelling a `Predicted`.
#[derive(Debug, Clone)]
pub struct Validated {
    record: Record,
    predicate_id: &'static str,
}

impl Validated {
    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn predicate_id(&self) -> &'static str {
        self.predicate_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidateError {
    PredicateFailed,
}

pub fn validate(predicted: Predicted, predicate_id: &'static str, predicate: &dyn Fn(&Record) -> bool) -> Result<Validated, ValidateError> {
    if predicate(&predicted.record) {
        Ok(Validated {
            record: predicted.record,
            predicate_id,
        })
    } else {
        Err(ValidateError::PredicateFailed)
    }
}

/// One streaming observation. `Partial` reports only buffered byte
/// counts: partial values are provisional and never inhabit the complete
/// state. Exactly one `Terminal` event ends every stream.
#[derive(Debug)]
pub enum StreamEvent {
    Partial { revision: u32, buffered: usize },
    // Boxed: `Predicted` carries a 32 KiB fixed record; keeping it inline
    // would make every event 33 KiB.
    Terminal(Box<Result<Predicted, InferError>>),
}

/// Drive a [`Request`] from a fake provider with a logical clock (one
/// tick per chunk, so tests are deterministic). Cancellation is checked
/// before every chunk; a provider failure retries the request (preserving
/// byte credit) when attempts remain. Returns the event stream ending in
/// exactly one `Terminal`.
pub fn infer_stream(plan: &Plan, provider: &mut FakeProvider, policy: &Policy, cancel: &dyn Fn(u64) -> bool) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    let mut request = Request::new(plan, false, policy.byte_limit, policy.chunk_limit, policy.attempts, policy.deadline);
    let mut now: u64 = 0;
    let result: Result<Predicted, InferError> = loop {
        if cancel(now) {
            let _ = request.cancel(request.epoch());
            break Err(InferError::Cancelled);
        }
        match provider.next_chunk() {
            None => {
                let mut out = Record::default();
                break match request.finish(request.epoch(), now, &mut out) {
                    Status::Ok => Ok(Predicted { record: out }),
                    status => Err(InferError::Status(status)),
                };
            }
            Some(Err(error)) => {
                if request.retry(request.epoch(), now) == Status::Ok {
                    provider.reset();
                    continue;
                }
                break Err(InferError::Provider(error));
            }
            Some(Ok(chunk)) => {
                now += 1;
                match request.append(request.epoch(), now, &chunk) {
                    Status::Ok => events.push(StreamEvent::Partial {
                        revision: request.chunks() as u32,
                        buffered: request.buffered(),
                    }),
                    status => break Err(InferError::Status(status)),
                }
            }
        }
    };
    events.push(StreamEvent::Terminal(Box::new(result)));
    events
}

/// Non-streaming inference: the `Terminal` result of [`infer_stream`].
pub fn infer(plan: &Plan, provider: &mut FakeProvider, policy: &Policy, cancel: &dyn Fn(u64) -> bool) -> Result<Predicted, InferError> {
    infer_stream(plan, provider, policy, cancel)
        .into_iter()
        .find_map(|event| match event {
            StreamEvent::Terminal(result) => Some(*result),
            StreamEvent::Partial { .. } => None,
        })
        .unwrap_or(Err(InferError::Status(Status::Terminal)))
}
