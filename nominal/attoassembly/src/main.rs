//! `atto-nominal-attoassembly PROGRAM.atto -o FOLDER` writes one module for each actor and the list `actors.tsv`.
//! A line of it has the file, the name of the actor, the types of its message and reply, and what their words are: `n` for a
//! number and `r` for a reference to an actor. It ends with the words that the actor is
//! started with, or `-` if it has no start step.
//! With `--text` it prints the modules instead.
use atto_nominal_attoassembly::Word;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: atto-nominal-attoassembly PROGRAM.atto -o FOLDER
       atto-nominal-attoassembly PROGRAM.atto --text";

fn run(arguments: &[String]) -> Result<(), String> {
    let (source, folder) = match arguments {
        [source, flag, folder] if flag == "-o" => (source, Some(Path::new(folder))),
        [source, flag] if flag == "--text" => (source, None),
        _ => return Err(USAGE.into()),
    };
    let actors = atto_nominal_attoassembly::compile(&atto_nominal_source::parse_file(Path::new(source))?)?;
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
        let words = |words: &[Word]| -> String { words.iter().map(|word| if *word == Word::Actor { 'r' } else { 'n' }).collect() };
        list += &format!(
            "{file}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            actor.name,
            actor.message,
            actor.reply.as_deref().unwrap_or("-"),
            words(&actor.message_words),
            "n".repeat(actor.reply_words),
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
