//! What the program needs for its strings and arrays, as functions of the module.
//!
//! A string is one i64: where its bytes begin in the memory of the turn, and above 32 bits how many there are. The bytes
//! never change, so a copy of the word is a copy of the string. An empty string may begin anywhere in use.
//!
//! An array is an i64 too: where its header lies. The header is such a word for the bytes of its elements, and how many bytes
//! there is room for. An element has one or more words of eight bytes. Whoever has the array sees what anyone does to it.
//! Nothing has its header at 0, so that is no array at all.
//!
//! The functions are written as words that work on the stack. A name pushes a local and `=name` sets it. `off` and `len`
//! turn a string into one half of its word. `take` pushes where new memory begins, and `copy` wants the destination, the
//! source and the length. Names that end in `?` are bools. `bytes` is the size of one element.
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
    /// The parts of a string between another one. They are where they were.
    Split,
    /// Its characters as numbers, in a new array.
    Codepoints,
    /// The string with these characters, or -1 if one of them is none.
    FromCodepoints,
    /// How many characters it has.
    Length,
    FromInt,
    FromBool,
    /// Whether some of the string is not in the first bytes of the memory.
    Outside,
    /// The same string, as a copy in new memory.
    Moved,
    /// The elements of an array as if they were a string. No array is an empty one.
    Whole,
    /// A copy of the elements of an array with strings, and behind it these strings. Their words then count from the second operand.
    Packed,
    /// The array with these elements, which came from outside. A bit of the fourth operand says whether that word of an element is
    /// a string, which has to be in the first bytes of the memory, and one of the fifth whether it is a bool.
    Opened,
    /// Gives the first array the elements of the second, which nobody uses any more.
    Given,
    /// The same string, if it began before the mark. If not, as a copy in new memory, and as if that began so much earlier.
    Collected,
    /// The same for an array. It can have several names, so it notes in the header that this is done.
    CollectedArray,
    /// The same array, after that for the strings in it. A bit of the mask says whether that word of an element is one.
    CollectedElements,
    /// The same array, without that note.
    Ready,
    /// A new array with room for so many bytes, which count as its elements.
    NewArray,
    /// Where an element is. It has to be there.
    At,
    /// The same, or 0 if it is not there.
    Maybe,
    /// Makes room for one more element, and says where.
    Grow,
    /// Takes the last element off and says where it was, or 0 if there is none.
    Pop,
    /// The same string, for bytes that move down by the third operand if they are at or after the second.
    Slid,
    /// The message of an error with this code word, which the second operand is unless that is the number of a `Fault`.
    FaultText,
    /// The first slot whose bit is not set.
    FreeSlot,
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
            Routine::Split => (
                "text part",
                "at found n array to stop",
                I64,
                "part len 0 == if fail else end
                 loop
                   text part at find =found
                   n 8 + =n
                   found 0 < leave?
                   found part len + =at
                 end
                 n 16 + take =array
                 array 16 + =to
                 array to n 32 << | store
                 array 8 + n store
                 0 =at
                 loop
                   text part at find =found
                   found 0 < if text len =stop else found =stop end
                   to stop at - 32 << text off at + | store
                   to 8 + =to
                   found 0 < leave?
                   found part len + =at
                 end
                 array",
            ),
            // An array has room for a character in each byte. Most text is ASCII, which needs all of it.
            Routine::Codepoints => (
                "text",
                "array at stop to one n",
                I64,
                "text len 8 * 16 + take =array
                 array 8 + text len 8 * store
                 array 16 + =to
                 text off =at
                 at text len + =stop
                 loop
                   at stop >= leave?
                   at load8 =one
                   at 1 + =at
                   one 128 >= if
                     one 224 < if one 31 & =one 1 =n else
                       one 240 < if one 15 & =one 2 =n else one 7 & =one 3 =n end
                     end
                     loop
                       n 0 == leave?
                       one 64 * at load8 63 & + =one
                       at 1 + =at
                       n 1 - =n
                     end
                   else end
                   to one store
                   to 8 + =to
                 end
                 array array 16 + to array 16 + - 32 << | store
                 array",
            ),
            Routine::FromCodepoints => (
                "array",
                "at stop begin to one n bad?",
                I64,
                "array load off =at
                 at array load len + =stop
                 array load len 2 / take =begin
                 begin =to
                 loop
                   at stop >= leave?
                   at load =one
                   at 8 + =at
                   one 0 < one 1114111 > either? one 55296 >= one 57343 <= both? either? =bad?
                   bad? leave?
                   one 128 < if to one store8 else
                     one 2048 < if to one 6 >> 192 | store8 1 =n else
                       one 65536 < if to one 12 >> 224 | store8 2 =n else to one 18 >> 240 | store8 3 =n end
                     end
                     loop
                       n 0 == leave?
                       n 1 - =n
                       to 1 + =to
                       to one n 6 * >> 63 & 128 | store8
                     end
                   end
                   to 1 + =to
                 end
                 bad? if -1 =begin else to begin - 32 << begin | =begin end
                 begin",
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
                "text",
                "to",
                I64,
                "text len take =to
                 to text off text len copy
                 text len 32 << to |",
            ),
            Routine::Whole => ("array", "r", I64, "array 0 != if array load =r else end r"),
            Routine::Packed => (
                "array begin words texts",
                "word to at stop n text new r",
                I64,
                "begin =r
                 array 0 != if
                   array load =word
                   word len take =to
                   to word off word len copy
                   to =at
                   to word len + =stop
                   loop
                     at stop >= leave?
                     texts n >> 1 & 0 != if
                       at load =text
                       text len take =new
                       new text off text len copy
                       at new begin - text len 32 << | store
                     else end
                     at 8 + =at
                     n 1 + =n
                     n words == if 0 =n else end
                   end
                   to word len 32 << | =r
                 else end
                 r",
            ),
            Routine::Opened => (
                "word most words texts bools",
                "at stop n one array",
                I64,
                "word len words 8 * / words 8 * * word len != if fail else end
                 texts bools | 0 != if
                   word off =at
                   at word len + =stop
                   loop
                     at stop >= leave?
                     at load =one
                     texts n >> 1 & 0 != one off one len + most > both? if fail else end
                     bools n >> 1 & 0 != one 0 < one 1 > either? both? if fail else end
                     at 8 + =at
                     n 1 + =n
                     n words == if 0 =n else end
                   end
                 else end
                 16 take =array
                 array word store
                 array 8 + word len store
                 array",
            ),
            Routine::Given => ("to from", "", I64, "to from load store to 8 + from 8 + load store to"),
            Routine::Collected => (
                "text mark by",
                "to r",
                I64,
                "text len 0 != if
                   text off mark < if text =r else
                     text len take =to
                     to text off text len copy
                     text len 32 << to by - | =r
                   end
                 else end
                 r",
            ),
            // Bit 31 of the word in the header is the note, and then the second word of one that moved says where to.
            Routine::CollectedArray => (
                "array mark by",
                "r word n to",
                I64,
                "array =r
                 array 0 != if
                   array load =word
                   word 2147483648 & 0 != if
                     array mark >= if array 8 + load =r else end
                   else
                     word len =n
                     array mark >= if
                       16 n + take =to
                       to 16 + word off n copy
                       to to 16 + by - n 32 << | store
                       to 8 + n store
                       to by - =r
                       array 8 + r store
                     else
                       word off mark >= if
                         n take =to
                         to word off n copy
                         to by - n 32 << | =word
                         array 8 + n store
                       else end
                     end
                     array word 2147483648 | store
                   end
                 else end
                 r",
            ),
            Routine::CollectedElements => (
                "array mark by words mask",
                "word at stop n",
                I64,
                "array 0 != if
                   array load =word
                   word 2147483648 & 0 == if
                     word off =at
                     at word len + =stop
                     loop
                       at stop >= leave?
                       mask n >> 1 & 0 != if at at load mark by collected store else end
                       at 8 + =at
                       n 1 + =n
                       n words == if 0 =n else end
                     end
                   else end
                 else end
                 array",
            ),
            Routine::Ready => (
                "array",
                "",
                I64,
                "array 0 != if array array load -2147483649 & store else end
                 array",
            ),
            Routine::NewArray => (
                "bytes",
                "array",
                I64,
                "bytes 16 + take =array
                 array array 16 + bytes 32 << | store
                 array 8 + bytes store
                 array",
            ),
            Routine::At => (
                "array index bytes",
                "word at",
                I64,
                "array load =word
                 index bytes * =at
                 index 0 < at word len >= either? if fail else end
                 word off at +",
            ),
            Routine::Maybe => (
                "array index bytes",
                "word r",
                I64,
                "array load =word
                 index 0 < index word len bytes / >= either? if else word off index bytes * + =r end
                 r",
            ),
            // In place if nothing lies behind the array. If not, the room doubles.
            Routine::Grow => (
                "array bytes",
                "word room to",
                I64,
                "array load =word
                 array 8 + load =room
                 word len bytes + room > if
                   word off room + used == if
                     bytes 64 | take =to
                     room bytes 64 | + =room
                   else
                     room 2 * bytes 64 | + =room
                     room take =to
                     to word off word len copy
                     word len 32 << to | =word
                   end
                   array 8 + room store
                 else end
                 array word bytes 32 << + store
                 word off word len +",
            ),
            Routine::Pop => (
                "array bytes",
                "word r",
                I64,
                "array load =word
                 word len 0 != if
                   word bytes 32 << - =word
                   array word store
                   word off word len + =r
                 else end
                 r",
            ),
            Routine::Slid => ("text from by", "r", I64, "text =r text off from >= if text by - =r else end r"),
            Routine::FreeSlot => (
                "used",
                "slot",
                I64,
                "loop
                   used slot >> 1 & 0 == leave?
                   slot 1 + =slot
                 end
                 slot",
            ),
            Routine::FaultText => (
                "code text",
                "at n",
                I64,
                "code 0 < if
                   40 take =at
                   code -1 == if at 2338042651316874857 store at 8 + 8606216600190023279 store 16 =n else
                   code -2 == if at 7957695010998479204 store at 8 + 8030592660760257056 store 16 =n else
                   code -3 == if at 8026294645210835059 store at 8 + 2338623226658451061 store at 16 + 7306930285237528175 store 24 =n else
                   code -4 == if at 5701667515024564579 store at 8 + 8447128297076782192 store at 16 + 2317427946395170670 store at 24 + 7957664967562391151 store at 32 + 28558080999825509 store 39 =n else
                     at 5917840297138348387 store at 8 + 8447128322797040485 store at 16 + 2317427946395170670 store at 24 + 8234023152164826735 store at 32 + 28558080999825522 store 39 =n
                   end end end end
                   n 32 << at | =text
                 else end
                 text",
            ),
        }
    }

    /// Whether it takes memory that a loop should give back. An array that grows needs no more than three times what it has at
    /// the end, so a loop that only does that has nothing to look after.
    fn takes(self) -> bool {
        use Routine::*;
        matches!(
            self,
            Concat | Replace | FromInt | FromBool | Moved | NewArray | Split | Codepoints | FromCodepoints | FaultText
        )
    }

    /// The only other function that one of them calls.
    pub fn calls(self) -> Option<Routine> {
        match self {
            Routine::Contains | Routine::Replace | Routine::Split => Some(Routine::Find),
            Routine::CollectedElements => Some(Routine::Collected),
            _ => None,
        }
    }

    /// Writes it. `inner` is the number and the steps of the one that it calls.
    pub fn write(self, inner: Option<(usize, usize)>) -> Compiled {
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
                instruction(&mut code, word, inner);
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
            changes: Vec::new(),
        }
    }
}

fn instruction(code: &mut Code, word: &str, inner: Option<(usize, usize)>) {
    let op = match word {
        "off" => {
            code.constant(Type::I64, LOW);
            AND64
        }
        "len" => {
            code.constant(Type::I64, 32);
            SHR64_UNSIGNED
        }
        "find" | "collected" => {
            let (function, steps) = inner.expect("the function that it calls");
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
        ">>" => SHR64_UNSIGNED,
        "either?" => OR,
        "both?" => AND,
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
        "used" => USED,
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
