//! AttoAssembly instructions as bytes, and what the validator counts about them.

/// Type of a value on the stack or in a local.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Type {
    /// A bool, an actor slot, or nothing at all.
    I32,
    /// An int.
    I64,
}

impl Type {
    pub fn tag(self) -> u8 {
        match self {
            Type::I32 => 1,
            Type::I64 => 2,
        }
    }
}

pub const XOR: u8 = 0x07;
pub const AND: u8 = 0x05;
pub const OR: u8 = 0x06;
pub const MUL: u8 = 0x04;
pub const EQ: u8 = 0x11;
pub const NE: u8 = 0x12;
pub const ADD64: u8 = 0x61;
pub const SUB64: u8 = 0x62;
pub const MUL64: u8 = 0x63;
pub const DIV64: u8 = 0x64;
pub const REM64: u8 = 0x65;
pub const AND64: u8 = 0x66;
pub const OR64: u8 = 0x67;
pub const XOR64: u8 = 0x68;
pub const SHL64: u8 = 0x69;
pub const SHR64: u8 = 0x6a;
pub const SHR64_UNSIGNED: u8 = 0x6b;
pub const EQ64: u8 = 0x6c;
pub const NE64: u8 = 0x6d;
pub const LT64: u8 = 0x6e;
pub const LE64: u8 = 0x6f;
pub const GT64: u8 = 0x70;
pub const GE64: u8 = 0x71;
pub const EXTEND: u8 = 0x72;
pub const NARROW: u8 = 0x73;
pub const GET: u8 = 0x20;
/// A word of the message, by its number.
pub const WORD: u8 = 0x43;
/// Puts the actor that such a word refers to in a slot.
pub const RECEIVE: u8 = 0x46;
pub const LOAD: u8 = 0x30;
pub const STORE: u8 = 0x31;
pub const LOAD64: u8 = 0x74;
pub const STORE64: u8 = 0x75;
pub const SPAWN: u8 = 0x40;
/// Starts an actor that has a start step, with words.
pub const SPAWN_WITH: u8 = 0x45;
pub const SEND: u8 = 0x41;
pub const STOP: u8 = 0x42;
/// Whether the start step runs for the first time.
pub const FIRST: u8 = 0x47;
/// The rest is only in version 9. Takes memory, and says where it begins.
pub const TAKE: u8 = 0x48;
/// How much memory is in use.
pub const USED: u8 = 0x49;
pub const RELEASE: u8 = 0x4a;
pub const LOAD8: u8 = 0x76;
pub const STORE8: u8 = 0x77;
pub const COPY: u8 = 0x78;
pub const COMPARE: u8 = 0x79;
/// The length of the tail of the message.
pub const TAIL: u8 = 0x4b;
pub const SEND_TAIL: u8 = 0x4c;
pub const SPAWN_TAIL: u8 = 0x4d;
pub const REPLY_TAIL: u8 = 0x4e;
/// A word of the state, by its number in two bytes.
pub const KEPT_GET: u8 = 0x54;
pub const KEPT_SET: u8 = 0x55;
pub const KEPT_TAIL: u8 = 0x56;
pub const KEEP_TAIL: u8 = 0x57;
pub const FAIL: u8 = 0x7f;
pub const END: u8 = 0xff;
/// The half of the word of a string that says where it begins.
pub const LOW: i64 = 0xffff_ffff;

/// Instructions after every call is expanded.
#[derive(Clone, Copy, Debug, Default)]
pub struct Steps {
    pub all: usize,
    /// Those that use the slot of an actor. They are slow to compile, so the format allows fewer.
    pub slots: usize,
}

impl std::ops::AddAssign for Steps {
    fn add_assign(&mut self, other: Steps) {
        self.all += other.all;
        self.slots += other.slots;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Code {
    pub bytes: Vec<u8>,
    pub steps: Steps,
}

impl Code {
    pub fn op(&mut self, op: u8) {
        self.bytes.push(op);
        self.steps += Steps {
            all: 1,
            slots: usize::from(matches!(op, 0x40..=0x42 | 0x44..=0x46 | 0x4c | 0x4d)),
        };
    }

    pub fn constant(&mut self, ty: Type, value: i64) {
        match ty {
            Type::I32 => {
                self.op(0x01);
                self.bytes.extend((value as i32).to_le_bytes());
            }
            Type::I64 => {
                self.op(0x60);
                self.bytes.extend(value.to_le_bytes());
            }
        }
    }

    pub fn get(&mut self, local: usize) {
        self.op(GET);
        self.bytes.push(local as u8);
    }

    pub fn set(&mut self, local: usize) {
        self.op(0x21);
        self.bytes.push(local as u8);
    }

    pub fn call(&mut self, function: usize, steps: Steps) {
        self.bytes.extend([0x22, function as u8]);
        self.steps += steps;
    }

    pub fn begin_if(&mut self) {
        self.op(0x23);
    }

    pub fn begin_else(&mut self) {
        self.op(0x24);
    }

    /// Ends a conditional or a loop.
    pub fn end(&mut self) {
        self.op(0x25);
    }

    pub fn begin_loop(&mut self) {
        self.op(0x27);
    }

    pub fn break_if(&mut self) {
        self.op(0x28);
    }

    pub fn kept(&mut self, op: u8, word: usize) {
        self.op(op);
        self.bytes.extend((word as u16).to_le_bytes());
    }

    /// Writes instructions at a place where the stack is empty.
    pub fn insert(&mut self, at: usize, other: Code) {
        self.bytes.splice(at..at, other.bytes);
        self.steps += other.steps;
    }

    pub fn append(&mut self, other: &Code) {
        self.bytes.extend_from_slice(&other.bytes);
        self.steps += other.steps;
    }
}

/// Instructions that push one value and leave the rest of the stack alone.
#[derive(Clone, Debug)]
pub struct Value {
    pub code: Code,
    pub ty: Type,
    pub constant: Option<i64>,
    /// Gives the same value wherever it stands in the turn, so it needs no copy to keep it.
    pub stable: bool,
    /// Most values it has on the stack at once.
    pub height: usize,
}

impl Value {
    pub fn constant(ty: Type, value: i64) -> Value {
        let mut code = Code::default();
        code.constant(ty, value);
        Value {
            code,
            ty,
            constant: Some(value),
            stable: true,
            height: 1,
        }
    }

    pub fn of(code: Code, ty: Type) -> Value {
        Value {
            code,
            ty,
            constant: None,
            stable: false,
            height: 1,
        }
    }

    /// All the operands, in order, and then one instruction that takes them.
    pub fn apply(operands: &[Value], ty: Type, last: impl FnOnce(&mut Code)) -> Value {
        let mut code = Code::default();
        operands.iter().for_each(|operand| code.append(&operand.code));
        last(&mut code);
        let height = operands.iter().enumerate().map(|(below, operand)| below + operand.height).max();
        Value {
            code,
            ty,
            constant: None,
            stable: false,
            height: height.unwrap_or(0).max(1),
        }
    }
}

const NAMES64: [&str; 17] = [
    "add", "sub", "mul", "div", "rem", "and", "or", "xor", "shl", "shr_s", "shr_u", "eq", "ne", "lt", "le", "gt", "ge",
];

/// One line per instruction of a whole module, indented by block.
pub fn listing(module: &[u8]) -> String {
    let memory = module[4] == 9;
    let mut at = if memory { 11 } else { 9 };
    // A count and that many types.
    let types = |at: &mut usize| {
        let count = module[*at] as usize;
        *at += 1 + count;
        let names = module[*at - count..*at]
            .iter()
            .map(|tag| ["i32", "i64", "actor"][*tag as usize - 1]);
        names.collect::<Vec<_>>()
    };
    let mut out = format!("message ({})\n", types(&mut at).join(" "));
    at += 1;
    let start = module[at - 1];
    if start > 0 {
        out += &format!("start ({})\n", types(&mut at).join(" "));
    }
    at += usize::from(start == 2);
    at += 1;
    for function in 0..module[at - 1] {
        let (parameters, locals) = (module[at] as usize, module[at + 1] as usize);
        let named: Vec<&str> = (module[at + 2..at + 2 + parameters + locals].iter())
            .map(|tag| if *tag == 1 { "i32" } else { "i64" })
            .collect();
        at += 2 + named.len();
        let results = types(&mut at);
        out += &format!(
            "function {function} ({}) locals ({}) -> ({})\n",
            named[..parameters].join(" "),
            named[parameters..].join(" "),
            results.join(" ")
        );
        at += 1;
        let mut depth = 1;
        loop {
            let op = module[at];
            at += 1;
            let mut number = |bytes: usize| {
                let raw = &module[at..at + bytes];
                at += bytes;
                raw.iter().rev().fold(0u64, |all, byte| all << 8 | u64::from(*byte))
            };
            let text = match op {
                0x01 => format!("i32 {}", number(4) as i32),
                0x60 => format!("i64 {}", number(8) as i64),
                GET => format!("get {}", number(1)),
                0x21 => format!("set {}", number(1)),
                0x22 => format!("call {}", number(1)),
                SPAWN => format!("spawn {}", number(1)),
                SPAWN_WITH => {
                    at += 1;
                    format!("spawn {} with ({})", module[at - 1], types(&mut at).join(" "))
                }
                0x61..=0x71 => format!("i64.{}", NAMES64[op as usize - 0x61]),
                MUL => "i32.mul".into(),
                AND => "i32.and".into(),
                OR => "i32.or".into(),
                XOR => "i32.xor".into(),
                EQ => "i32.eq".into(),
                NE => "i32.ne".into(),
                0x23 => "if".into(),
                0x24 => "else".into(),
                0x25 => "end".into(),
                0x27 => "loop".into(),
                0x28 => "break_if".into(),
                LOAD => "i32.load".into(),
                STORE => "i32.store".into(),
                EXTEND => "i64.extend_i32".into(),
                NARROW => "i32.narrow_i64".into(),
                LOAD64 => "i64.load".into(),
                STORE64 => "i64.store".into(),
                WORD => format!("word {}", number(1)),
                RECEIVE => format!("receive {}", number(1)),
                SEND => format!("send ({})", types(&mut at).join(" ")),
                SEND_TAIL => format!("send ({}) with a tail", types(&mut at).join(" ")),
                SPAWN_TAIL => {
                    at += 2;
                    format!("spawn {} with ({}) and a tail", module[at - 2], types(&mut at).join(" "))
                }
                KEPT_GET => format!("kept {}", number(2)),
                KEPT_SET => format!("keep {}", number(2)),
                KEPT_TAIL => "kept_tail".into(),
                KEEP_TAIL => "keep_tail".into(),
                REPLY_TAIL => "reply_tail".into(),
                TAIL => "tail".into(),
                TAKE => "take".into(),
                USED => "used".into(),
                RELEASE => "release".into(),
                LOAD8 => "i64.load8".into(),
                STORE8 => "i64.store8".into(),
                COPY => "copy".into(),
                COMPARE => "compare".into(),
                FIRST => "first".into(),
                STOP => "stop".into(),
                FAIL => "fail".into(),
                END => break,
                other => format!("{other:#04x}"),
            };
            depth -= usize::from(matches!(op, 0x24 | 0x25));
            out += &format!("{}{text}\n", "  ".repeat(depth));
            depth += usize::from(matches!(op, 0x23 | 0x24 | 0x27));
        }
    }
    out
}
