//! Hardware watchpoints. **Owner: Rahik (P4.11).** D10; agent context §6.4,
//! §7.6; Brand ch. 9–10.
//!
//! - `watch E`: E must be an LO lvalue (a variable or field). Its address
//!   goes in a free debug register dr0–dr3 as a write watch of the value's
//!   DWARF width (int 4, bool 1, reference 8). dr7 slot i: local-enable bit
//!   `2i`, RW bits at `16 + 4i` (`01` = writes), LEN bits at `18 + 4i`
//!   (`00` 1, `01` 2, `11` 4, `10` 8 bytes).
//! - `watch a.f` also watches `a`'s slot, so if the collector moves the
//!   object (rewriting `a`'s root slot) the field address is re-resolved and
//!   re-armed. A field watch takes two of the four slots.
//! - A trap (the process layer has already decoded and cleared dr6) is
//!   reported only when the rendered value changed, as gdb suppresses
//!   same-value writes; otherwise execution goes on silently.
//! - FILE:L is the write site: the trap is taken after the writing
//!   instruction, so look up `pc - 1`. A write inside the runtime (the GC
//!   write barrier for reference fields) reports the nearest LO frame's
//!   line, the call that made it (Decision 15, option (a)).

use super::breakpoints::Point;
use super::{running, Engine};
use crate::error::{Error, Result};
use crate::model::{Addr, TypeId};
use crate::process::{Launcher, Memory, Process};
use crate::script::{Expr, SourceExpr};
use crate::transcript::Event;
use crate::value::{self, RenderMode};

const DR7: usize = 7;
const SLOTS: usize = 4;

#[derive(Clone, Debug)]
pub struct Watch {
    /// Script text, echoed in `Hardware watchpoint N: EXPR`.
    pub expr: String,
    /// The parsed expression (decides how the value renders).
    pub parsed: Expr,
    pub addr: Addr,
    pub ty: TypeId,
    pub width: u64,
    /// The debug-register slot watching `addr`.
    pub slot: usize,
    /// For `a.f`: the slot watching `a`'s home, and `f`'s offset.
    pub base: Option<BaseWatch>,
    /// Rendered value at the last report, for Old/New.
    pub last_value: String,
}

#[derive(Clone, Copy, Debug)]
pub struct BaseWatch {
    pub slot: usize,
    pub home: Addr,
    pub offset: u64,
}

/// dr7 bits enabling slot `slot` as a write watchpoint of `width` bytes.
pub fn dr7_bits(slot: usize, width: u64) -> u64 {
    let len: u64 = match width {
        1 => 0b00,
        2 => 0b01,
        8 => 0b10,
        _ => 0b11, // 4
    };
    let rw_write: u64 = 0b01;
    (1 << (2 * slot)) | (rw_write << (16 + 4 * slot)) | (len << (18 + 4 * slot))
}

/// Every dr7 bit that belongs to slot `slot`.
fn dr7_mask(slot: usize) -> u64 {
    (0b11 << (2 * slot)) | (0b1111 << (16 + 4 * slot))
}

impl<L: Launcher> Engine<L> {
    fn used_slots(&self) -> Vec<usize> {
        self.points
            .points
            .values()
            .filter_map(|p| match p {
                Point::Watchpoint(w) => Some(w),
                Point::Breakpoint { .. } => None,
            })
            .flat_map(|w| std::iter::once(w.slot).chain(w.base.map(|b| b.slot)))
            .collect()
    }

    fn arm(&mut self, slot: usize, addr: Addr, width: u64) -> Result<()> {
        let proc = running(&mut self.proc)?;
        proc.set_debug_reg(slot, addr)?;
        let dr7 = proc.debug_reg(DR7)?;
        proc.set_debug_reg(DR7, (dr7 & !dr7_mask(slot)) | dr7_bits(slot, width))
    }

    fn disarm_slot(&mut self, slot: usize) -> Result<()> {
        let proc = running(&mut self.proc)?;
        let dr7 = proc.debug_reg(DR7)?;
        proc.set_debug_reg(DR7, dr7 & !dr7_mask(slot))?;
        proc.set_debug_reg(slot, 0)
    }

    /// Release a deleted watchpoint's slots, once it is out of the table. A
    /// base slot shared with another field watch stays armed. Nothing to do
    /// once the debuggee is gone.
    pub(super) fn disarm(&mut self, watch: &Watch) -> Result<()> {
        if self.proc.is_none() {
            return Ok(());
        }
        self.disarm_slot(watch.slot)?;
        if let Some(base) = watch.base {
            if !self.used_slots().contains(&base.slot) {
                self.disarm_slot(base.slot)?;
            }
        }
        Ok(())
    }

    /// The slot already watching `home` as some field watch's base.
    fn base_slot_for(&self, home: Addr) -> Option<usize> {
        self.points.points.values().find_map(|p| match p {
            Point::Watchpoint(Watch { base: Some(b), .. }) if b.home == home => Some(b.slot),
            _ => None,
        })
    }

    fn render_watched(&mut self, watch_expr: &Expr, addr: Addr, ty: TypeId) -> Result<String> {
        let mem = running(&mut self.proc)?;
        let mode = match watch_expr {
            Expr::Field { .. } => RenderMode::Field,
            _ => RenderMode::Full,
        };
        value::render_at(mem, &self.debug.program, ty, addr, mode)
    }

    pub(super) fn set_watchpoint(&mut self, expr: &SourceExpr) -> Result<Vec<Event>> {
        let place = self.evaluate(&expr.expr)?;
        let super::eval::Place::Typed { addr, ty } = place else {
            return Err(Error::Eval(format!(
                "Cannot watch constant value `{}'.",
                expr.text
            )));
        };
        let width = self.debug.program.types[ty].value_size();

        // `a.f`: also watch `a`'s slot, to follow the object if it moves.
        let base = match &expr.expr {
            Expr::Field { base, .. } => match self.evaluate(base)? {
                super::eval::Place::Typed { addr: home, .. } => {
                    let obj = running(&mut self.proc)?.read_u64(home)?;
                    Some((home, addr - obj))
                }
                _ => None,
            },
            _ => None,
        };

        // Slots: one for the value, plus one for the base unless another
        // field watch on the same base already watches it.
        let used = self.used_slots();
        let mut free = (0..SLOTS).filter(|s| !used.contains(s));
        let exhausted =
            || Error::Eval("Hardware watchpoints exhausted (four debug registers).".into());
        let slot = free.next().ok_or_else(exhausted)?;
        let base = match base {
            None => None,
            Some((home, offset)) => {
                let (bslot, fresh) = match self.base_slot_for(home) {
                    Some(shared) => (shared, false),
                    None => (free.next().ok_or_else(exhausted)?, true),
                };
                Some((
                    BaseWatch {
                        slot: bslot,
                        home,
                        offset,
                    },
                    fresh,
                ))
            }
        };

        self.arm(slot, addr, width)?;
        if let Some((b, true)) = base {
            self.arm(b.slot, b.home, 8)?;
        }
        let base = base.map(|(b, _)| b);
        let last_value = self.render_watched(&expr.expr, addr, ty)?;
        let number = self.points.allocate();
        self.points.points.insert(
            number,
            Point::Watchpoint(Watch {
                expr: expr.text.clone(),
                parsed: expr.expr.clone(),
                addr,
                ty,
                width,
                slot,
                base,
                last_value,
            }),
        );
        Ok(vec![Event::WatchpointSet {
            number,
            expr: expr.text.clone(),
        }])
    }

    /// dr6-style bits for every armed watch slot.
    pub(super) fn watch_slot_mask(&self) -> u64 {
        self.used_slots().iter().fold(0, |m, s| m | 1 << s)
    }

    /// Whether any watched value differs from its last report.
    pub(super) fn any_watch_changed(&mut self) -> Result<bool> {
        let watches: Vec<Watch> = self
            .points
            .points
            .values()
            .filter_map(|p| match p {
                Point::Watchpoint(w) => Some(w.clone()),
                Point::Breakpoint { .. } => None,
            })
            .collect();
        for w in watches {
            if self.render_watched(&w.parsed, w.addr, w.ty)? != w.last_value {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Handle a debug-register trap. `Some(events)` reports changed values;
    /// `None` means every fired watch kept its value, so execution goes on.
    pub(super) fn watch_trap(&mut self, dr6: u64) -> Result<Option<Vec<Event>>> {
        let fired: Vec<usize> = (0..SLOTS).filter(|s| dr6 & (1 << s) != 0).collect();
        let numbers: Vec<u32> = self
            .points
            .points
            .iter()
            .filter_map(|(&n, p)| match p {
                Point::Watchpoint(w)
                    if fired.contains(&w.slot)
                        || w.base.is_some_and(|b| fired.contains(&b.slot)) =>
                {
                    Some(n)
                }
                _ => None,
            })
            .collect();

        let mut changed = Vec::new();
        for number in numbers {
            let Some(Point::Watchpoint(mut watch)) = self.points.points.get(&number).cloned()
            else {
                continue;
            };
            if let Some(base) = watch.base {
                // Follow the object if its reference moved (or was reassigned).
                let obj = running(&mut self.proc)?.read_u64(base.home)?;
                let addr = obj.wrapping_add(base.offset);
                if obj != 0 && addr != watch.addr {
                    watch.addr = addr;
                    self.arm(watch.slot, addr, watch.width)?;
                }
            }
            let new = self.render_watched(&watch.parsed, watch.addr, watch.ty)?;
            if new != watch.last_value {
                let old = std::mem::replace(&mut watch.last_value, new.clone());
                changed.push((number, watch.expr.clone(), old, new));
            }
            self.points.points.insert(number, Point::Watchpoint(watch));
        }
        if changed.is_empty() {
            return Ok(None);
        }

        let pos = self.write_site()?;
        Ok(Some(
            changed
                .into_iter()
                .map(|(number, expr, old, new)| Event::WatchpointHit {
                    number,
                    expr,
                    file: pos.file.clone(),
                    line: pos.line,
                    old,
                    new,
                })
                .collect(),
        ))
    }

    /// The line of the instruction that wrote: `pc - 1` in LO code, else the
    /// nearest LO frame (the runtime call that did the write).
    fn write_site(&mut self) -> Result<super::SourcePos> {
        let pc = running(&mut self.proc)?.regs()?.rip;
        let in_lo = self
            .debug
            .program
            .subprogram_containing(pc - 1)
            .is_some_and(|s| !s.external);
        match (in_lo, self.source_pos(pc - 1)) {
            (true, Some(pos)) => Ok(pos),
            _ => self.nearest_lo_position(),
        }
    }
}
