//! `atto-nominal-wasm PROGRAM.atto -o OUTPUT.wasm`, or `--text` for a listing. With `--tenant-vm` the output holds the
//! program's actors for a tenant VM instead of a program to run.
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: atto-nominal-wasm PROGRAM.atto -o OUTPUT.wasm
       atto-nominal-wasm PROGRAM.atto --text
       atto-nominal-wasm --tenant-vm [--state-bytes N] PROGRAM.atto -o OUTPUT.wasm
       atto-nominal-wasm --emit-borrow-report PROGRAM.atto --out REPORT.jsonl --compiler-git-sha SHA";
/// What an actor can keep between turns, unless the build says otherwise.
const STATE_BYTES: u32 = 16 << 10;
/// The host keeps two copies outside the actor's memory, and allows 1 MiB for them.
const MAX_STATE_BYTES: u32 = 500 << 10;

fn run(arguments: &[String]) -> Result<(), String> {
    if let [mode, rest @ ..] = arguments
        && mode == "--emit-borrow-report"
    {
        return match rest {
            [source, out, output, sha, commit] if out == "--out" && sha == "--compiler-git-sha" => {
                let report = atto_nominal_wasm::borrow_report(Path::new(source), commit)?;
                std::fs::File::create_new(output)
                    .and_then(|mut file| file.write_all(report.as_bytes()))
                    .map_err(|error| format!("{output}: {error}"))
            }
            _ => Err(USAGE.into()),
        };
    }
    let (tenant, rest) = match arguments {
        [first, rest @ ..] if first == "--tenant-vm" => (true, rest),
        _ => (false, arguments),
    };
    let (state_bytes, rest) = match rest {
        [flag, bytes, rest @ ..] if tenant && flag == "--state-bytes" => {
            let bytes: u32 = bytes.parse().map_err(|_| USAGE)?;
            if !(64..=MAX_STATE_BYTES).contains(&bytes) || !bytes.is_multiple_of(8) {
                return Err(format!("--state-bytes must be a multiple of 8 from 64 to {MAX_STATE_BYTES}"));
            }
            (bytes, rest)
        }
        _ => (STATE_BYTES, rest),
    };
    match rest {
        [source, flag, output] if flag == "-o" => {
            let program = atto_nominal_source::parse_file(Path::new(source))?;
            let module = match tenant {
                true => atto_nominal_wasm::compile_tenant(&program, state_bytes)?,
                false => atto_nominal_wasm::compile(&program)?,
            };
            std::fs::write(output, module).map_err(|error| format!("{output}: {error}"))
        }
        [source, flag] if flag == "--text" && !tenant => {
            let program = atto_nominal_source::parse_file(Path::new(source))?;
            print!("{}", atto_nominal_wasm::listing(&program)?);
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("atto-nominal-wasm: {error}");
            ExitCode::FAILURE
        }
    }
}
