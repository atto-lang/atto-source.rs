//! `atto-nominal-attoassembly PROGRAM.atto -o FOLDER` writes one module for each actor and the list `actors.tsv`.
//! With `--text` it prints the modules instead.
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
        list += &format!(
            "{file}\t{}\t{}\t{}\n",
            actor.name,
            actor.message,
            actor.reply.as_deref().unwrap_or("-")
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
