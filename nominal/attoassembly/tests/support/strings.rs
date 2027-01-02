//! Messages, replies and state with strings, as a host sees them.
use super::machine::{self, Done, Failure, Kept};
use atto_assembly_validator::structured::Program;
use atto_nominal_attoassembly::Word;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Item {
    Number(i64),
    Text(String),
}

impl From<i64> for Item {
    fn from(number: i64) -> Self {
        Item::Number(number)
    }
}

impl From<&str> for Item {
    fn from(text: &str) -> Self {
        Item::Text(text.into())
    }
}

impl From<String> for Item {
    fn from(text: String) -> Self {
        Item::Text(text)
    }
}

/// The words, and the strings one behind the other.
pub fn packed(items: &[Item]) -> (Vec<i64>, Vec<u8>) {
    let mut tail = Vec::new();
    let word = |item: &Item| match item {
        Item::Number(number) => *number,
        Item::Text(text) => {
            let word = tail.len() as i64 | (text.len() as i64) << 32;
            tail.extend(text.as_bytes());
            word
        }
    };
    (items.iter().map(word).collect(), tail)
}

/// The string of each word that is one.
pub fn opened(words: &[i64], tail: &[u8], kinds: &[Word]) -> Vec<Item> {
    assert_eq!(words.len(), kinds.len());
    let item = |(word, kind): (&i64, &Word)| match kind {
        Word::Text => {
            let (from, length) = ((*word & 0xffff_ffff) as usize, (*word as u64 >> 32) as usize);
            Item::Text(String::from_utf8(tail[from..from + length].to_vec()).expect("text"))
        }
        _ => Item::Number(*word),
    };
    words.iter().zip(kinds).map(item).collect()
}

/// A turn of an actor that replies.
pub fn ask(plan: &Program, reply: &[Word], kept: &mut Kept, message: &[Item], fuel: usize) -> Result<Vec<Item>, Failure> {
    let (words, tail) = packed(message);
    let Done { reply: given, tail, .. } = machine::turn_with_tail(plan, &words, &tail, None, kept, fuel)?;
    Ok(opened(&given, &tail, reply))
}

/// What an actor has before its first turn.
pub fn nothing(plan: &Program) -> Kept {
    Kept {
        words: vec![0; plan.kept as usize / 8],
        tail: Vec::new(),
    }
}
