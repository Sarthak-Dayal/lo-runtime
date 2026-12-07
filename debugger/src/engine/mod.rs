//! The debugger engine: one [`Command`] in, zero or more [`Event`]s out.
//! **Owner: Rahik.** Both front ends (batch, REPL) drive this; it never
//! touches ptrace or stdout directly.
//!
//! Each concern is its own file with its own `impl Engine` block:
//! [`breakpoints`] (P4.9), [`step`] (P4.9), [`unwind`] (P4.10b),
//! [`eval`] (P4.10b), [`watch`] (P4.11).

pub mod breakpoints;
pub mod eval;
mod snapshot;
pub mod step;
pub mod unwind;
pub mod watch;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::dwarf::DebugData;
use crate::error::{Error, Result};
use crate::model::{Addr, Symbol};
use crate::process::Launcher;
use crate::script::Command;
use crate::transcript::Event;

use breakpoints::PointTable;

pub struct Engine<L: Launcher> {
    launcher: L,
    /// `None` before `run` and after the debuggee exits.
    proc: Option<L::Proc>,
    debug: DebugData,
    symbols: Vec<Symbol>,
    /// Breakpoints and watchpoints, one numbering from 1.
    points: PointTable,
    /// Addresses that currently hold `0xCC`, with the byte each replaced.
    /// Kept per address, not per breakpoint, so two breakpoints on one
    /// address never save each other's `0xCC` as the "original" byte.
    planted: BTreeMap<Addr, u8>,
    /// Engine-internal breakpoints (a return address for `next`, a callee's
    /// first statement for `step`), planted alongside the user's.
    temp_breaks: BTreeSet<Addr>,
    /// Saved values from a stop in the current debuggee.
    snapshot: Option<snapshot::SavedSnapshot>,
}

/// Where a pc is in the source, as transcripts print it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePos {
    /// Base name of the source file.
    pub file: String,
    pub line: u32,
    /// The containing subprogram's `DW_AT_name`.
    pub function: String,
}

/// The running debuggee, borrowed apart from the rest of the engine so
/// callers can use other fields at the same time.
fn running<P>(proc: &mut Option<P>) -> Result<&mut P> {
    proc.as_mut()
        .ok_or_else(|| Error::Process("The program is not being run.".into()))
}

impl<L: Launcher> Engine<L> {
    pub fn new(launcher: L, debug: DebugData, symbols: Vec<Symbol>) -> Self {
        Engine {
            launcher,
            proc: None,
            debug,
            symbols,
            points: PointTable::default(),
            planted: BTreeMap::new(),
            temp_breaks: BTreeSet::new(),
            snapshot: None,
        }
    }

    pub fn execute(&mut self, command: &Command) -> Result<Vec<Event>> {
        match command {
            Command::Run => self.run(),
            Command::Continue => self.resume_continue(),
            Command::Break(spec) => self.set_breakpoint(spec),
            Command::Delete(n) => self.delete_point(*n),
            Command::StepI => self.step_instruction(),
            Command::Step => self.step_line(),
            Command::Next => self.next_line(),
            Command::Backtrace => self.backtrace(),
            Command::InfoLocals => self.info_locals(),
            Command::Print(e) => self.print(e),
            Command::Snapshot(e) => self.capture_snapshot(e),
            Command::Diff => self.diff_snapshot(),
            Command::Examine(e) => self.examine(e),
            Command::SetVar { lvalue, value } => self.set_var(lvalue, value),
            Command::Watch(e) => self.set_watchpoint(e),
        }
    }

    fn proc(&mut self) -> Result<&mut L::Proc> {
        running(&mut self.proc)
    }

    /// Launch (killing any earlier run), plant every breakpoint, and
    /// continue to the first stop.
    fn run(&mut self) -> Result<Vec<Event>> {
        self.forget_process();
        self.proc = Some(self.launcher.launch()?);
        self.sync_breakpoints()?;
        self.resume_until_stop()
    }

    /// Drop the debuggee (a live one is killed) and everything planted in it.
    fn forget_process(&mut self) {
        self.proc = None;
        self.planted.clear();
        self.temp_breaks.clear();
        self.snapshot = None;
    }

    /// The source position of `pc`: the containing subprogram, and the line
    /// of the greatest row at or below `pc` inside that subprogram's range
    /// (the range bound stops a pc borrowing a neighbouring function's line,
    /// D6). `None` for code with no line rows (runtime, generated code).
    pub(crate) fn source_pos(&self, pc: Addr) -> Option<SourcePos> {
        let sub = self.debug.program.subprogram_containing(pc)?;
        let lines = &self.debug.lines;
        let row = lines
            .rows
            .iter()
            .filter(|r| !r.end_sequence && r.address >= sub.low_pc && r.address <= pc)
            .max_by_key(|r| r.address)?;
        Some(SourcePos {
            file: lines.file_base_name(row).to_string(),
            line: row.line,
            function: sub.name.clone(),
        })
    }
}
