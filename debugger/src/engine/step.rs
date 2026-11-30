//! Resuming and stepping. **Owner: Rahik (P4.9).** D6; Brand ch. 14.
//! gdb is the oracle; calibrate every rule here on the course host.
//!
//! - `continue`: step over a breakpoint at the pc, then run to the next stop.
//!   A software-breakpoint stop rewinds the pc to the `0xCC` address.
//! - `stepi`: one instruction; report the pc's line (greatest row ≤ pc within
//!   the containing subprogram, proposed rule, D6).
//! - `step`: single-step until the pc lands on the start of an `is_stmt` row
//!   with a different line number. Entering a function with no line info
//!   (runtime, `lo_entry`, generated code): run to its return address and
//!   keep stepping. Entering an LO callee: skip rows before `prologue_end`.
//! - `next`: like `step`, but over a call: temporary breakpoint at the
//!   return address, accepted only when the CFA is not deeper than at the
//!   start (recursion).
//! - Returning into a caller mid-line: keep stepping to the next line start.
//! - Leaving `Main.main` is never stepped (scripts use `continue`).

use super::{running, Engine};
use crate::error::{Error, Result};
use crate::process::{Launcher, Process, StopReason};
use crate::transcript::Event;

impl<L: Launcher> Engine<L> {
    /// `continue`: step over a breakpoint at pc, run to the next stop.
    pub(super) fn resume_continue(&mut self) -> Result<Vec<Event>> {
        self.proc()?;
        if let Some(stop) = self.step_over_breakpoint()? {
            return self.report_stop(stop);
        }
        self.resume_until_stop()
    }

    /// Continue until a stop the transcript reports. Stops for ordinary
    /// signals are passed through: the signal is delivered on the next
    /// resume, and the grammar has no line for it.
    pub(super) fn resume_until_stop(&mut self) -> Result<Vec<Event>> {
        loop {
            let proc = running(&mut self.proc)?;
            proc.cont()?;
            match proc.wait()? {
                StopReason::Signal(_) => continue,
                stop => return self.report_stop(stop),
            }
        }
    }

    /// Turn a stop from `cont` into transcript events.
    fn report_stop(&mut self, stop: StopReason) -> Result<Vec<Event>> {
        match stop {
            StopReason::SoftwareBreak => self.report_breakpoint_hit(),
            StopReason::Exited(code) => {
                self.forget_process();
                Ok(vec![Event::Exited { code }])
            }
            StopReason::Signaled(sig) => {
                self.forget_process();
                // TODO(P4.12c): the grammar has no line for this; settle what
                // gdb's "Program terminated with signal" maps to.
                Err(Error::Process(format!("debuggee killed by signal {sig}")))
            }
            // TODO(P4.11): watchpoint hits.
            StopReason::HardwareBreak { dr6 } => Err(Error::Process(format!(
                "hardware stop (dr6 = {dr6:#x}) but watchpoints are not implemented yet"
            ))),
            StopReason::SingleStep | StopReason::Signal(_) => Err(Error::Process(format!(
                "unexpected stop while continuing: {stop:?}"
            ))),
        }
    }

    /// After `int3` the pc is one past the breakpoint byte: rewind it so the
    /// debuggee looks stopped *at* the breakpoint, then report which one.
    fn report_breakpoint_hit(&mut self) -> Result<Vec<Event>> {
        let proc = running(&mut self.proc)?;
        let mut regs = proc.regs()?;
        let addr = regs.rip - 1;
        if !self.planted.contains_key(&addr) {
            return Err(Error::Process(format!(
                "int3 at {addr:#x} that the debugger did not plant"
            )));
        }
        regs.rip = addr;
        proc.set_regs(&regs)?;
        let number = self
            .points
            .breakpoint_at(addr)
            .ok_or_else(|| Error::Process(format!("planted {addr:#x} has no breakpoint")))?;
        let pos = self
            .source_pos(addr)
            .ok_or_else(|| Error::Eval(format!("no line information at {addr:#x}")))?;
        Ok(vec![Event::BreakpointHit {
            number,
            file: pos.file,
            line: pos.line,
        }])
    }

    pub(super) fn step_instruction(&mut self) -> Result<Vec<Event>> {
        todo!("P4.9: stepi")
    }

    pub(super) fn step_line(&mut self) -> Result<Vec<Event>> {
        todo!("P4.9: step")
    }

    pub(super) fn next_line(&mut self) -> Result<Vec<Event>> {
        todo!("P4.9: next")
    }
}
