//! Resuming and stepping. **Owner: Rahik (P4.9).** D6; LO ref §9.3; Brand ch. 14.
//! gdb is the oracle; calibrate every rule here on the course host.
//!
//! - `continue`: run to the next reported stop. A planted breakpoint at the
//!   pc is stepped over first; a software-breakpoint stop rewinds the pc onto
//!   the `0xCC` address; same-value watchpoint traps resume silently.
//! - `stepi`: one instruction; report the pc's line (greatest row ≤ pc in
//!   the containing subprogram). In code without line rows (the runtime),
//!   report the nearest LO frame's line instead.
//! - `step`: single-step until the pc is at the start of an `is_stmt` row
//!   for a different line, or in a different frame (the CFA differs).
//!   - Entering an LO function: run to its first statement after the
//!     prologue (the `prologue_end` row, as `break FN` uses) and stop there.
//!   - Entering code without line rows (runtime, `lo_entry`, generated
//!     constructors and I/O methods): run to its return and keep stepping.
//! - `next`: like `step`, but runs every call to its return.
//! - Returning into a caller mid-line keeps stepping to the caller's next
//!   statement, because a mid-line return address is not a row start.
//!
//! Calls are recognised by their stack effect, so no instruction decoder is
//! needed: after one step `rsp` dropped by 8 and the pushed word is a return
//! address just past the old pc. Running to a return address accepts the
//! hit only once `rsp` is above the callee's entry `rsp`, so a recursive
//! call returning to the same address deeper in the stack does not count.
//!
//! A step that ends on a user breakpoint reports `Hit breakpoint`, as gdb
//! does; a watchpoint that fires mid-step ends the step with its report.

use super::{running, Engine};
use crate::error::{Error, Result};
use crate::model::Addr;
use crate::process::{Launcher, Memory, Process, Regs, StopReason};
use crate::transcript::Event;

/// x86-64 instructions are at most 15 bytes.
const MAX_INSTRUCTION: u64 = 15;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Over {
    /// `step`: enter LO functions.
    LoCalls,
    /// `next`: run every call to its return.
    AllCalls,
}

/// How a run to a temporary breakpoint ended.
enum RunTo {
    Arrived,
    /// Something reportable happened first (a user breakpoint, a watchpoint,
    /// the exit); the step ends with these events.
    Interrupted(Vec<Event>),
}

impl<L: Launcher> Engine<L> {
    /// `continue`.
    pub(super) fn resume_continue(&mut self) -> Result<Vec<Event>> {
        self.proc()?;
        self.resume_until_stop()
    }

    /// Continue until a stop the transcript reports.
    pub(super) fn resume_until_stop(&mut self) -> Result<Vec<Event>> {
        loop {
            let stop = self.continue_once()?;
            if let Some(events) = self.report_async(stop)? {
                return Ok(events);
            }
        }
    }

    /// Resume once, stepping over a breakpoint planted at the pc first, and
    /// return the next stop. Ordinary signals pass through: they are
    /// delivered by the resume after the stop that reported them.
    fn continue_once(&mut self) -> Result<StopReason> {
        let pc = running(&mut self.proc)?.regs()?.rip;
        if self.planted.contains_key(&pc) {
            match self.raw_step()? {
                StopReason::SingleStep | StopReason::Signal(_) => {}
                other => return Ok(other),
            }
        }
        loop {
            let proc = running(&mut self.proc)?;
            proc.cont()?;
            match proc.wait()? {
                StopReason::Signal(_) => continue,
                stop => return Ok(stop),
            }
        }
    }

    /// Events for a stop reached while running freely, or `None` when the
    /// stop is silent (a watchpoint write that kept the value) and running
    /// should go on.
    fn report_async(&mut self, stop: StopReason) -> Result<Option<Vec<Event>>> {
        match stop {
            StopReason::SoftwareBreak => {
                let addr = self.rewind_onto_breakpoint()?;
                self.breakpoint_report(addr).map(Some)
            }
            StopReason::HardwareBreak { dr6 } => self.watch_trap(dr6),
            StopReason::Exited(code) => {
                self.forget_process();
                Ok(Some(vec![Event::Exited { code }]))
            }
            StopReason::Signaled(sig) => {
                self.forget_process();
                // TODO(P4.12c): the grammar has no line for this; settle what
                // gdb's "Program terminated with signal" maps to.
                Err(Error::Process(format!("debuggee killed by signal {sig}")))
            }
            StopReason::SingleStep | StopReason::Signal(_) => Err(Error::Process(format!(
                "unexpected stop while continuing: {stop:?}"
            ))),
        }
    }

    /// After `int3` the pc is one past the breakpoint byte: move it back so
    /// the debuggee is stopped *at* the breakpoint. Returns that address.
    fn rewind_onto_breakpoint(&mut self) -> Result<Addr> {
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
        Ok(addr)
    }

    fn breakpoint_report(&self, addr: Addr) -> Result<Vec<Event>> {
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

    /// The report for a step that ended at `pc`: `Hit breakpoint` if a user
    /// breakpoint is there, else `Stopped:` with the pc's line (or the
    /// nearest LO frame's, in code without lines).
    fn step_report(&mut self, pc: Addr) -> Result<Vec<Event>> {
        if self.points.breakpoint_at(pc).is_some() {
            return self.breakpoint_report(pc);
        }
        let pos = match self.source_pos(pc) {
            Some(pos) => pos,
            None => self.nearest_lo_position()?,
        };
        Ok(vec![Event::Stopped {
            file: pos.file,
            line: pos.line,
        }])
    }

    /// Run until the pc reaches `addr` with `rsp` above `rsp_floor`
    /// (`None`: any arrival counts), via a temporary breakpoint.
    fn run_to(&mut self, addr: Addr, rsp_floor: Option<u64>) -> Result<RunTo> {
        let newly_planted = self.temp_breaks.insert(addr);
        self.sync_breakpoints()?;
        let outcome = self.run_to_inner(addr, rsp_floor);
        if newly_planted {
            self.temp_breaks.remove(&addr);
            self.sync_breakpoints()?;
        }
        outcome
    }

    fn run_to_inner(&mut self, addr: Addr, rsp_floor: Option<u64>) -> Result<RunTo> {
        loop {
            match self.continue_once()? {
                StopReason::SoftwareBreak => {
                    let at = self.rewind_onto_breakpoint()?;
                    if at == addr {
                        let rsp = running(&mut self.proc)?.regs()?.rsp;
                        if rsp_floor.is_none_or(|floor| rsp > floor) {
                            return Ok(RunTo::Arrived);
                        }
                        continue; // a deeper (recursive) visit
                    }
                    return self.breakpoint_report(at).map(RunTo::Interrupted);
                }
                stop => {
                    if let Some(events) = self.report_async(stop)? {
                        return Ok(RunTo::Interrupted(events));
                    }
                }
            }
        }
    }

    /// `stepi`.
    pub(super) fn step_instruction(&mut self) -> Result<Vec<Event>> {
        self.proc()?;
        match self.raw_step()? {
            StopReason::SingleStep | StopReason::Signal(_) => {}
            StopReason::HardwareBreak { dr6 } => {
                if let Some(events) = self.watch_trap(dr6)? {
                    return Ok(events);
                }
            }
            stop => return self.report_async(stop).map(Option::unwrap_or_default),
        }
        let pc = running(&mut self.proc)?.regs()?.rip;
        self.step_report(pc)
    }

    /// `step`.
    pub(super) fn step_line(&mut self) -> Result<Vec<Event>> {
        self.step_source_line(Over::LoCalls)
    }

    /// `next`.
    pub(super) fn next_line(&mut self) -> Result<Vec<Event>> {
        self.step_source_line(Over::AllCalls)
    }

    fn step_source_line(&mut self, over: Over) -> Result<Vec<Event>> {
        let start = running(&mut self.proc)?.regs()?;
        let start_line = self.source_pos(start.rip).map(|p| p.line);
        let start_cfa = self.cfa_at(start.rip, &start)?;
        let mut before = start;
        loop {
            match self.raw_step()? {
                StopReason::SingleStep | StopReason::Signal(_) => {}
                StopReason::HardwareBreak { dr6 } => {
                    if let Some(events) = self.watch_trap(dr6)? {
                        return Ok(events);
                    }
                }
                stop => return self.report_async(stop).map(Option::unwrap_or_default),
            }
            let regs = running(&mut self.proc)?.regs()?;
            let pc = regs.rip;

            if let Some(return_address) = self.just_called(&before, &regs)? {
                if over == Over::LoCalls && self.has_lines(pc) {
                    let first = self.first_statement(pc);
                    return match self.run_to(first, None)? {
                        RunTo::Arrived => self.step_report(first),
                        RunTo::Interrupted(events) => Ok(events),
                    };
                }
                match self.run_to(return_address, Some(regs.rsp))? {
                    RunTo::Arrived => {}
                    RunTo::Interrupted(events) => return Ok(events),
                }
                before = running(&mut self.proc)?.regs()?;
                continue;
            }

            if !self.has_lines(pc) {
                // Left LO code without a call (returned out of Main.main):
                // no line can come back, so run on, as gdb's step would.
                return self.resume_until_stop();
            }
            if self.is_statement_start(pc) {
                let line = self.source_pos(pc).map(|p| p.line);
                let cfa = self.cfa_at(pc, &regs)?;
                if line != start_line || cfa != start_cfa {
                    return self.step_report(pc);
                }
            }
            before = regs;
        }
    }

    /// If the instruction just stepped was a call, its return address.
    fn just_called(&mut self, before: &Regs, after: &Regs) -> Result<Option<Addr>> {
        if after.rsp != before.rsp.wrapping_sub(8) {
            return Ok(None);
        }
        let pushed = running(&mut self.proc)?.read_u64(after.rsp)?;
        let after_call = pushed > before.rip && pushed <= before.rip + MAX_INSTRUCTION;
        Ok(after_call.then_some(pushed))
    }

    /// Whether `pc` is in an LO function that has line rows (not the
    /// external C `main` wrapper, not generated code).
    fn has_lines(&self, pc: Addr) -> bool {
        self.debug
            .program
            .subprogram_containing(pc)
            .is_some_and(|sub| !sub.external)
            && self.source_pos(pc).is_some()
    }

    fn is_statement_start(&self, pc: Addr) -> bool {
        self.debug
            .lines
            .rows
            .iter()
            .any(|r| r.address == pc && r.is_stmt && !r.end_sequence)
    }

    /// The first statement of the function entered at `pc`: where
    /// `break FN` would stop.
    fn first_statement(&self, pc: Addr) -> Addr {
        match self.debug.program.subprogram_containing(pc) {
            Some(sub) => self.after_prologue(sub),
            None => pc,
        }
    }

    /// The position of the innermost LO frame, for stops in code without
    /// lines (a `stepi` into the runtime, a write inside the GC barrier).
    pub(super) fn nearest_lo_position(&mut self) -> Result<super::SourcePos> {
        let frames = self.frames()?;
        for (level, frame) in frames.iter().enumerate() {
            let pc = frame.lookup_pc(level);
            let lo = self
                .debug
                .program
                .subprogram_containing(pc)
                .is_some_and(|s| !s.external);
            if let (true, Some(pos)) = (lo, self.source_pos(pc)) {
                return Ok(pos);
            }
        }
        Err(Error::Eval("no LO frame on the stack".into()))
    }
}
