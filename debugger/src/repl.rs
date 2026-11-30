//! Interactive front end. **Owner: Rahik (P4.12c).** A thin loop over the
//! same engine as batch mode: read a line, parse it with
//! [`crate::script::parse_command`], run it, print the transcript lines.
//! Unlike batch mode, an error prints and the session goes on, as in gdb.
//! Blank lines are ignored; `quit` / `q` or end of input ends the session.

use std::io::{BufRead, Write};

use crate::engine::Engine;
use crate::error::Result;
use crate::process::Launcher;
use crate::{script, transcript};

pub const PROMPT: &str = "(lo-debugger) ";

pub fn run<L: Launcher>(
    engine: &mut Engine<L>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<()> {
    let mut line = String::new();
    loop {
        write!(out, "{PROMPT}")?;
        out.flush()?;
        line.clear();
        if input.read_line(&mut line)? == 0 {
            writeln!(out)?;
            return Ok(());
        }
        let command = line.trim();
        match command {
            "" => continue,
            "quit" | "q" => return Ok(()),
            _ => {}
        }
        let result = script::parse_command(command).and_then(|c| engine.execute(&c));
        match result {
            Ok(events) => {
                for event in &events {
                    write!(out, "{}", transcript::render(event))?;
                }
            }
            Err(e) => writeln!(out, "{e}")?,
        }
    }
}
