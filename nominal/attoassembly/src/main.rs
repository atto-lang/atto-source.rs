//! `atto-nominal-attoassembly PROGRAM.atto -o FOLDER` writes one module for each actor and the list `actors.tsv`.
//! A line of it has the file, the name of the actor, the types of its message and reply, and what their words are: `n` for a
//! number, `r` for a reference to an actor and `s` for a string, whose bytes come behind the words.
//! `a(ns)` is an array, whose elements come there too: here each is a number and a string. It ends with the words that the actor is
//! started with, or `-` if it has no start step.
//! With `--text` it prints the modules instead. `--turn`, `--state` and `--start` set how many bytes the strings of an actor
//! may have: those of one turn, of its state and of what it is started with.
use atto_nominal_attoassembly::{Limits, Word};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: atto-nominal-attoassembly PROGRAM.atto -o FOLDER
       atto-nominal-attoassembly PROGRAM.atto --text
options: --turn BYTES, --state BYTES, --start BYTES";

fn words(words: &[Word]) -> String {
    let letter = |word: &Word| match word {
        Word::Number => "n".into(),
        Word::Actor => "r".into(),
        Word::Text => "s".into(),
        Word::Array(element) => format!("a({})", self::words(element)),
    };
    words.iter().map(letter).collect()
}

fn run(arguments: &[String]) -> Result<(), String> {
    let (mut limits, mut rest) = (Limits::default(), Vec::new());
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let limit = match argument.as_str() {
            "--turn" => &mut limits.turn,
            "--state" => &mut limits.state,
            "--start" => &mut limits.start,
            _ => {
                rest.push(argument.as_str());
                continue;
            }
        };
        *limit = arguments.next().and_then(|bytes| bytes.parse().ok()).ok_or(USAGE)?;
    }
    let (source, folder) = match rest.as_slice() {
        [source, flag, folder] if *flag == "-o" => (source, Some(Path::new(folder))),
        [source, flag] if *flag == "--text" => (source, None),
        _ => return Err(USAGE.into()),
    };
    let actors = atto_nominal_attoassembly::compile_within(&atto_nominal_source::parse_file(Path::new(source))?, &limits)?;
    let Some(folder) = folder else {
        for (kind, actor) in actors.iter().enumerate() {
            print!("actor {kind} {}\n{}", actor.name, atto_nominal_attoassembly::listing(&actor.module));
        }
        return Ok(());
    };
    let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
    std::fs::create_dir_all(folder).map_err(failed)?;
    let mut list = String::new();
    for (kind, actor) in actors.iter().enumerate() {
        let file = format!("{kind}.atab");
        std::fs::write(folder.join(&file), &actor.module).map_err(failed)?;
        list += &format!(
            "{file}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            actor.name,
            actor.message,
            actor.reply.as_deref().unwrap_or("-"),
            words(&actor.message_words),
            words(&actor.reply_words),
            actor.start_words.as_deref().map_or_else(|| "-".into(), words)
        );
    }
    std::fs::write(folder.join("actors.tsv"), list).map_err(failed)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("atto-nominal-attoassembly: {error}");
            ExitCode::FAILURE
        }
    }
}
