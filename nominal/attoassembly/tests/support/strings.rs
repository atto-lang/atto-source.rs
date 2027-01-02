//! Messages, replies and state with strings, as a host sees them.
use super::machine::{self, Done, Failure, Kept};
use atto_assembly_validator::structured::Program;
use atto_nominal_attoassembly::Word;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Item {
    Number(i64),
    Text(String),
    /// The words of its elements, one element behind the other.
    Array(Vec<Item>),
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

impl<T: Clone + Into<Item>> From<&[T]> for Item {
    fn from(all: &[T]) -> Self {
        Item::Array(all.iter().cloned().map(T::into).collect())
    }
}

/// The words, and the strings and arrays one behind the other.
pub fn packed(items: &[Item]) -> (Vec<i64>, Vec<u8>) {
    let mut tail = Vec::new();
    let words = items.iter().map(|item| word(item, &mut tail)).collect();
    (words, tail)
}

fn word(item: &Item, tail: &mut Vec<u8>) -> i64 {
    let (from, length) = match item {
        Item::Number(number) => return *number,
        Item::Text(text) => {
            tail.extend(text.as_bytes());
            (tail.len() - text.len(), text.len())
        }
        Item::Array(items) => {
            let from = tail.len();
            tail.resize(from + 8 * items.len(), 0);
            for (at, item) in items.iter().enumerate() {
                let word = word(item, tail);
                tail[from + 8 * at..][..8].copy_from_slice(&word.to_le_bytes());
            }
            (from, 8 * items.len())
        }
    };
    from as i64 | (length as i64) << 32
}

/// The string or array of each word that is one.
pub fn opened(words: &[i64], tail: &[u8], kinds: &[Word]) -> Vec<Item> {
    assert_eq!(words.len(), kinds.len());
    let bytes = |word: i64| &tail[(word & 0xffff_ffff) as usize..][..(word as u64 >> 32) as usize];
    let item = |(word, kind): (&i64, &Word)| match kind {
        Word::Text => Item::Text(String::from_utf8(bytes(*word).to_vec()).expect("text")),
        Word::Array(element) => {
            let (words, rest) = bytes(*word).as_chunks::<8>();
            assert!(rest.is_empty() && words.len().is_multiple_of(element.len()));
            let words: Vec<i64> = words.iter().map(|word| i64::from_le_bytes(*word)).collect();
            let kinds: Vec<Word> = element.iter().cycle().take(words.len()).cloned().collect();
            Item::Array(opened(&words, tail, &kinds))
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
