//! CLI. **Owner: Rahik (P4.12c).** The exact command line depends on the P4
//! grading contract, which is not published yet; this shape is provisional:
//!
//! ```text
//! lo-debugger [--batch SCRIPT] [--output FILE] [--stdin FILE] PROGRAM [ARGS...]
//! ```
//!
//! Without `--batch`, starts the interactive prompt. The transcript goes to
//! stdout; the debuggee's own output goes to `--output` (default `/dev/null`).

use std::path::PathBuf;
use std::process::ExitCode;

// Only the Linux build reads these fields; the macOS build refuses to run.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code)
)]
struct Cli {
    batch: Option<PathBuf>,
    output: Option<PathBuf>,
    stdin: Option<PathBuf>,
    program: PathBuf,
    args: Vec<String>,
}

const USAGE: &str =
    "usage: lo-debugger [--batch SCRIPT] [--output FILE] [--stdin FILE] PROGRAM [ARGS...]";

fn parse_cli() -> Result<Cli, String> {
    let mut args = std::env::args().skip(1);
    let (mut batch, mut output, mut stdin) = (None, None, None);
    let program = loop {
        let arg = args.next().ok_or(USAGE)?;
        let slot = match arg.as_str() {
            "--batch" => &mut batch,
            "--output" => &mut output,
            "--stdin" => &mut stdin,
            _ => break PathBuf::from(arg),
        };
        *slot = Some(PathBuf::from(args.next().ok_or(USAGE)?));
    };
    Ok(Cli {
        batch,
        output,
        stdin,
        program,
        args: args.collect(),
    })
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn run(cli: Cli) -> lo_debugger::error::Result<()> {
    use lo_debugger::process::live::{LaunchOptions, LiveLauncher};
    let launcher = LiveLauncher(LaunchOptions {
        program: cli.program.clone(),
        args: cli.args,
        output: cli.output,
        stdin: cli.stdin,
    });
    match cli.batch {
        Some(script) => {
            let script = std::fs::read_to_string(script)?;
            let mut stdout = std::io::stdout().lock();
            lo_debugger::run_batch_to(launcher, &cli.program, &script, &mut stdout)
        }
        None => {
            let mut engine = lo_debugger::load_engine(launcher, &cli.program)?;
            let stdin = std::io::stdin();
            lo_debugger::repl::run(&mut engine, &mut stdin.lock(), &mut std::io::stdout())
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn run(_cli: Cli) -> lo_debugger::error::Result<()> {
    Err(lo_debugger::error::Error::Process(
        "live debugging needs Linux x86-64 (ptrace); use the mock in tests".into(),
    ))
}

fn main() -> ExitCode {
    let result = parse_cli()
        .map_err(|e| e.to_string())
        .and_then(|cli| run(cli).map_err(|e| e.to_string()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lo-debugger: {e}");
            ExitCode::FAILURE
        }
    }
}
