//! CFI unwinding and `backtrace`. **Owner: Rahik (P4.10b).**
//! LO ref §9.6; D7; Brand ch. 16.
//!
//! Unwinding walks [`crate::dwarf::cfi::Cfi::unwind_row`] frame by frame:
//! the row's CFA rule gives this frame's CFA, its register rules recover the
//! caller's registers (unlisted ones keep their value), the return-address
//! column gives the caller's pc, and the caller's `rsp` is this frame's CFA.
//! It stops at a pc with no FDE, an undefined or zero return address, or a
//! CFA that fails to grow (a corrupt or looping stack).
//!
//! In caller frames the pc is a return address, which can already belong to
//! the next line or even the next function, so the CFI row and the source
//! line are looked up at `pc - 1`, the call instruction, as gdb does.
//!
//! `backtrace` keeps only LO frames: a pc inside a subprogram DIE that is not
//! the external C `main` wrapper and has line rows. That drops `lo_entry`,
//! the runtime, libc, and generated code (implicit constructors, preamble I/O
//! methods: they are emitted without line rows, so they have no FILE:L to
//! print; D7 leaves their visibility open, settle from the published
//! triples). K counts from 0 over the kept frames. ARGS omit `this` and show
//! non-null references as `<heap>`.

use super::{running, Engine};
use crate::error::{Error, Result};
use crate::model::{Addr, CfaRule, RegRule};
use crate::process::{Launcher, Memory, Process, Regs};
use crate::transcript::{Event, FrameLine};
use crate::value::{self, RenderMode};

/// Deeper than any LO program we debug; stops a runaway walk.
const MAX_FRAMES: usize = 4096;

/// One physical frame, innermost first.
#[derive(Clone, Debug)]
pub struct Frame {
    /// The frame's pc: where it is stopped (frame 0) or will return to.
    pub pc: Addr,
    pub cfa: Addr,
    pub regs: Regs,
}

impl Frame {
    /// The address to look up CFI and source lines at: the pc itself in the
    /// innermost frame, the call instruction (`pc - 1`) in callers.
    pub fn lookup_pc(&self, level: usize) -> Addr {
        if level == 0 {
            self.pc
        } else {
            self.pc - 1
        }
    }
}

/// CFA = base register + offset, per the row.
fn cfa_of(rule: CfaRule, regs: &Regs) -> Result<Addr> {
    let CfaRule::RegOffset { reg, offset } = rule;
    let base = regs
        .dwarf(reg)
        .ok_or_else(|| Error::Unsupported(format!("CFA based on DWARF register {reg}")))?;
    Ok(base.wrapping_add_signed(offset))
}

impl<L: Launcher> Engine<L> {
    /// The CFA of a frame stopped with `regs`, looking CFI up at
    /// `lookup_pc`. `None` when no FDE covers it.
    pub(super) fn cfa_at(&self, lookup_pc: Addr, regs: &Regs) -> Result<Option<Addr>> {
        match self.debug.cfi.unwind_row(lookup_pc)? {
            Some(row) => cfa_of(row.cfa, regs).map(Some),
            None => Ok(None),
        }
    }

    /// Physical frames from the current stop outward, unfiltered.
    pub(super) fn frames(&mut self) -> Result<Vec<Frame>> {
        let mut regs = running(&mut self.proc)?.regs()?;
        let mut frames: Vec<Frame> = Vec::new();
        while frames.len() < MAX_FRAMES {
            let level = frames.len();
            let lookup = if level == 0 { regs.rip } else { regs.rip - 1 };
            let Some(row) = self.debug.cfi.unwind_row(lookup)? else {
                break;
            };
            let cfa = cfa_of(row.cfa, &regs)?;
            if frames.last().is_some_and(|callee| cfa <= callee.cfa) {
                break;
            }
            frames.push(Frame {
                pc: regs.rip,
                cfa,
                regs,
            });

            // Recover the caller's registers from this frame's rules.
            let mem = running(&mut self.proc)?;
            let mut caller = regs;
            let mut return_address = None;
            for (&reg, &rule) in &row.rules {
                let value = match rule {
                    RegRule::Undefined => None,
                    RegRule::SameValue => regs.dwarf(reg),
                    RegRule::Offset(n) => Some(mem.read_u64(cfa.wrapping_add_signed(n))?),
                    RegRule::ValOffset(n) => Some(cfa.wrapping_add_signed(n)),
                    RegRule::Register(r) => regs.dwarf(r),
                };
                if reg == row.ra_reg {
                    return_address = value;
                } else if let Some(v) = value {
                    caller.set_dwarf(reg, v);
                }
            }
            match return_address {
                Some(ra) if ra != 0 => {
                    caller.rip = ra;
                    caller.rsp = cfa;
                    regs = caller;
                }
                _ => break,
            }
        }
        Ok(frames)
    }

    pub(super) fn backtrace(&mut self) -> Result<Vec<Event>> {
        let frames = self.frames()?;
        let mut lines = Vec::new();
        for (level, frame) in frames.iter().enumerate() {
            let pc = frame.lookup_pc(level);
            let program = &self.debug.program;
            let Some(sub) = program.subprogram_containing(pc) else {
                continue;
            };
            if sub.external {
                continue;
            }
            let Some(pos) = self.source_pos(pc) else {
                continue;
            };
            let mem: &mut dyn Memory = running(&mut self.proc)?;
            let mut args = Vec::new();
            for param in sub.params.iter().filter(|p| !p.artificial) {
                let addr = param.location.address(frame.cfa);
                let v = value::render_at(mem, program, param.type_id, addr, RenderMode::Arg)?;
                args.push((param.name.clone(), v));
            }
            lines.push(FrameLine {
                level: lines.len(),
                function: pos.function,
                args,
                file: pos.file,
                line: pos.line,
            });
        }
        if lines.is_empty() {
            return Err(Error::Eval("No LO frames on the stack.".into()));
        }
        Ok(vec![Event::Backtrace(lines)])
    }
}
