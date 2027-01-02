//! What the program needs for its strings, as functions of the module.
//!
//! A string is one i64: where its bytes begin in the memory of the turn, and above 32 bits how many there are. The bytes
//! never change, so a copy of the word is a copy of the string. An empty string may begin anywhere in use.
//!
//! The functions are written as words that work on the stack. A name pushes a local and `=name` sets it. `off` and `len`
//! turn a string into one half of its word. `take` pushes where new memory begins, and `copy` wants the destination, the
//! source and the length. Names that end in `?` are bools.
use crate::Compiled;
use crate::code::*;

/// A function that is always the same.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Routine {
    Concat,
    Equal,
    StartsWith,
    /// Where the second string is in the first, not before the third operand, or -1. The second is not empty.
    Find,
    Contains,
    Replace,
    /// How many characters it has.
    Length,
    FromInt,
    FromBool,
    /// Whether some of the string is not in the first bytes of the memory.
    Outside,
    /// The same string, as a copy in new memory if it began at or after the second operand.
    Moved,
    /// The same string, for bytes that move down by the third operand if they are at or after the second.
    Slid,
}

/// Parameters, locals, result and body.
type Text = (&'static str, &'static str, Type, &'static str);

impl Routine {
    fn text(self) -> Text {
        use Type::{I32, I64};
        match self {
            Routine::Concat => (
                "a b",
                "to n r",
                I64,
                "a len =n
                 n 0 == if b =r else
                   b len 0 == if a =r else
                     n b len + take =to
                     to a off n copy
                     to n + b off b len copy
                     n b len + 32 << to | =r
                   end
                 end
                 r",
            ),
            Routine::Equal => ("a b", "r?", I32, "a len b len == if a off b off a len compare 0 == =r? else end r?"),
            Routine::StartsWith => (
                "text start",
                "r?",
                I32,
                "start len text len <= if text off start off start len compare 0 == =r? else end r?",
            ),
            Routine::Find => (
                "text part from",
                "last first r",
                I64,
                "-1 =r
                 text len part len - =last
                 part off load8 =first
                 loop
                   from last > leave?
                   text off from + load8 first == if
                     text off from + part off part len compare 0 == if from =r else end
                   else end
                   r 0 >= leave?
                   from 1 + =from
                 end
                 r",
            ),
            Routine::Contains => (
                "text part",
                "r?",
                I32,
                "part len 0 == if true =r? else text part 0 find 0 >= =r? end r?",
            ),
            // First counts, so that the new string has its memory at once.
            Routine::Replace => (
                "text part by",
                "count at found to begin r",
                I64,
                "part len 0 == if fail else end
                 loop
                   text part at find =found
                   found 0 < leave?
                   count 1 + =count
                   found part len + =at
                 end
                 count 0 == if text =r else
                   text len count part len * - count by len * + take =begin
                   begin =to
                   0 =at
                   loop
                     text part at find =found
                     found 0 < if text len at - =count else found at - =count end
                     to text off at + count copy
                     to count + =to
                     found 0 < leave?
                     to by off by len copy
                     to by len + =to
                     found part len + =at
                   end
                   to begin - 32 << begin | =r
                 end
                 r",
            ),
            // Every byte but those that go on with a character. Most text is ASCII, so eight at once if they are.
            Routine::Length => (
                "text",
                "at stop n step",
                I64,
                "text off =at
                 at text len + =stop
                 loop
                   at stop >= leave?
                   0 =step
                   at 8 + stop <= if
                     at load -9187201950435737472 & 0 == if 8 =step else end
                   else end
                   step 0 == if
                     at load8 192 & 128 != if n 1 + =n else end
                     1 =step
                   else n step + =n end
                   at step + =at
                 end
                 n",
            ),
            // Works with the negative number, because the least int has no positive one.
            Routine::FromInt => (
                "value",
                "minus? rest at stop",
                I64,
                "value 0 < =minus?
                 minus? if else 0 value - =value end
                 24 take 24 + =stop
                 stop =at
                 loop
                   at 1 - =at
                   value 10 / =rest
                   at 48 rest 10 * value - + store8
                   rest =value
                   value 0 == leave?
                 end
                 minus? if at 1 - =at at 45 store8 else end
                 stop at - 32 << at |",
            ),
            Routine::FromBool => (
                "value?",
                "at n",
                I64,
                "8 take =at
                 value? if at 1702195828 store 4 =n else at 435728179558 store 5 =n end
                 n 32 << at |",
            ),
            Routine::Outside => ("text most", "", I32, "text off text len + most >"),
            Routine::Moved => (
                "text mark",
                "to r",
                I64,
                "text len 0 != if
                   text off mark < if text =r else
                     text len take =to
                     to text off text len copy
                     text len 32 << to | =r
                   end
                 else end
                 r",
            ),
            Routine::Slid => ("text from by", "r", I64, "text =r text off from >= if text by - =r else end r"),
        }
    }

    /// Whether it takes memory.
    fn takes(self) -> bool {
        use Routine::*;
        matches!(self, Concat | Replace | FromInt | FromBool | Moved)
    }

    /// The only other function that one of them calls.
    pub fn calls(self) -> Option<Routine> {
        matches!(self, Routine::Contains | Routine::Replace).then_some(Routine::Find)
    }

    /// Writes it. `find` is the number and the steps of `Find`.
    pub fn write(self, find: Option<(usize, usize)>) -> Compiled {
        let (parameters, locals, result, body) = self.text();
        let names: Vec<&str> = parameters.split_whitespace().chain(locals.split_whitespace()).collect();
        let types: Vec<Type> = (names.iter())
            .map(|name| if name.ends_with('?') { Type::I32 } else { Type::I64 })
            .collect();
        let place = |name: &str| names.iter().position(|known| *known == name);
        let mut code = Code::default();
        for word in body.split_whitespace() {
            if let Some(local) = place(word) {
                code.get(local);
            } else if let Some(local) = word.strip_prefix('=').and_then(place) {
                code.set(local);
            } else if let Ok(number) = word.parse() {
                code.constant(Type::I64, number);
            } else {
                instruction(&mut code, word, find);
            }
        }
        let own = parameters.split_whitespace().count();
        Compiled {
            parameters: types[..own].to_vec(),
            locals: types[own..].to_vec(),
            results: vec![result],
            code,
            height: 8,
            host: false,
            throws: false,
            takes: self.takes(),
            text_state: false,
        }
    }
}

fn instruction(code: &mut Code, word: &str, find: Option<(usize, usize)>) {
    let op = match word {
        "off" => {
            code.constant(Type::I64, LOW);
            AND64
        }
        "len" => {
            code.constant(Type::I64, 32);
            SHR64_UNSIGNED
        }
        "find" => {
            let (function, steps) = find.expect("the function that finds a string");
            return code.call(function, steps);
        }
        "true" => return code.constant(Type::I32, 1),
        "+" => ADD64,
        "-" => SUB64,
        "*" => MUL64,
        "/" => DIV64,
        "&" => AND64,
        "|" => OR64,
        "<<" => SHL64,
        "==" => EQ64,
        "!=" => NE64,
        "<" => LT64,
        "<=" => LE64,
        ">" => GT64,
        ">=" => GE64,
        "if" => return code.begin_if(),
        "else" => return code.begin_else(),
        "end" => return code.end(),
        "loop" => return code.begin_loop(),
        "leave?" => return code.break_if(),
        "take" => TAKE,
        "load" => LOAD64,
        "store" => STORE64,
        "load8" => LOAD8,
        "store8" => STORE8,
        "copy" => COPY,
        "compare" => COMPARE,
        "fail" => FAIL,
        other => panic!("{other} is no instruction"),
    };
    code.op(op);
}
