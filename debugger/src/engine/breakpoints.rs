//! Breakpoint/watchpoint table and software breakpoints. **Owner: Rahik (P4.9).**
//! Agent context §6.3, D6; LO ref §9.3; Brand ch. 7, 14.
//!
//! Resolution (all rules calibrated against the fixture's line table):
//! - `break FN` / `break Class.method`: each matching non-external
//!   subprogram's `prologue_end` row (fallback: its second row). A bare
//!   name matches by `DW_AT_name`; `Class.method` also needs the link symbol
//!   at the subprogram's `low_pc` to be that class's method (or constructor,
//!   when `method == Class`), since DIEs carry no class.
//! - `break FILE:L`: `is_stmt` rows for line L, one per function (its lowest
//!   address). A row at a function's `low_pc` moves to `prologue_end`. A line
//!   with no rows (a declaration, `}`) slides forward to the next line that
//!   has some, as gdb does. Never an `end_sequence` row.
//! - `break *ADDR`: that address.
//!
//! A breakpoint may resolve to several addresses (one name in several
//! classes); the transcript reports the lowest. Planting is per address
//! ([`Engine::sync_breakpoints`]): save the byte, write `0xCC`.

use std::collections::{BTreeMap, BTreeSet};

use super::{running, Engine};
use crate::error::{Error, Result};
use crate::model::{Addr, LineRow, Subprogram, SymbolKind};
use crate::process::{Launcher, Memory, Process, StopReason};
use crate::script::BreakSpec;
use crate::transcript::Event;

pub(super) const INT3: u8 = 0xcc;

#[derive(Clone, Debug)]
pub enum Point {
    /// Sorted, non-empty, deduplicated.
    Breakpoint {
        addrs: Vec<Addr>,
    },
    Watchpoint(super::watch::Watch),
}

#[derive(Debug, Default)]
pub struct PointTable {
    pub points: BTreeMap<u32, Point>,
    pub next_number: u32,
}

impl PointTable {
    /// Next shared number, starting at 1.
    pub fn allocate(&mut self) -> u32 {
        self.next_number += 1;
        self.next_number
    }

    /// Every address some breakpoint wants planted.
    pub fn breakpoint_addrs(&self) -> BTreeSet<Addr> {
        self.points
            .values()
            .filter_map(|p| match p {
                Point::Breakpoint { addrs } => Some(addrs.iter().copied()),
                Point::Watchpoint(_) => None,
            })
            .flatten()
            .collect()
    }

    /// The lowest-numbered breakpoint with a location at `addr`.
    pub fn breakpoint_at(&self, addr: Addr) -> Option<u32> {
        self.points.iter().find_map(|(&n, p)| match p {
            Point::Breakpoint { addrs } if addrs.contains(&addr) => Some(n),
            _ => None,
        })
    }
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl<L: Launcher> Engine<L> {
    pub(super) fn set_breakpoint(&mut self, spec: &BreakSpec) -> Result<Vec<Event>> {
        let addrs = self.resolve(spec)?;
        let pos = self
            .source_pos(addrs[0])
            .ok_or_else(|| Error::Eval(format!("no line information at {:#x}", addrs[0])))?;
        let number = self.points.allocate();
        self.points
            .points
            .insert(number, Point::Breakpoint { addrs });
        self.sync_breakpoints()?;
        Ok(vec![Event::BreakpointSet {
            number,
            file: pos.file,
            line: pos.line,
            function: pos.function,
        }])
    }

    pub(super) fn delete_point(&mut self, number: u32) -> Result<Vec<Event>> {
        match self.points.points.remove(&number) {
            None => Err(Error::Eval(format!("No breakpoint number {number}."))),
            Some(Point::Breakpoint { .. }) => {
                self.sync_breakpoints()?;
                Ok(vec![])
            }
            Some(Point::Watchpoint(watch)) => {
                self.disarm(&watch)?;
                Ok(vec![])
            }
        }
    }

    /// Make the debuggee's planted `0xCC`s match the breakpoint table plus
    /// the engine's temporary breakpoints. A no-op before `run`; `run` calls
    /// it after launching.
    pub(super) fn sync_breakpoints(&mut self) -> Result<()> {
        let Some(proc) = self.proc.as_mut() else {
            return Ok(());
        };
        let mut wanted = self.points.breakpoint_addrs();
        wanted.extend(self.temp_breaks.iter().copied());
        let stale: Vec<(Addr, u8)> = self
            .planted
            .iter()
            .filter(|(addr, _)| !wanted.contains(addr))
            .map(|(&a, &b)| (a, b))
            .collect();
        for (addr, original) in stale {
            proc.write(addr, &[original])?;
            self.planted.remove(&addr);
        }
        for addr in wanted {
            if let std::collections::btree_map::Entry::Vacant(slot) = self.planted.entry(addr) {
                slot.insert(proc.read_u8(addr)?);
                proc.write(addr, &[INT3])?;
            }
        }
        Ok(())
    }

    /// Execute exactly one instruction. If a planted `0xCC` sits at the pc,
    /// the real instruction under it runs instead: restore the byte,
    /// single-step, replant (Brand ch. 7).
    pub(super) fn raw_step(&mut self) -> Result<StopReason> {
        let proc = running(&mut self.proc)?;
        let pc = proc.regs()?.rip;
        let original = self.planted.get(&pc).copied();
        if let Some(byte) = original {
            proc.write(pc, &[byte])?;
        }
        proc.single_step()?;
        let stop = proc.wait()?;
        let gone = matches!(stop, StopReason::Exited(_) | StopReason::Signaled(_));
        if original.is_some() && !gone {
            proc.write(pc, &[INT3])?;
        }
        // A single-stepped instruction that also writes a watched location
        // should report both in dr6; QEMU's TCG reports only the step. Check
        // the watched values in software so the write is never missed.
        if stop == StopReason::SingleStep && self.any_watch_changed()? {
            return Ok(StopReason::HardwareBreak {
                dr6: self.watch_slot_mask(),
            });
        }
        Ok(stop)
    }

    fn resolve(&self, spec: &BreakSpec) -> Result<Vec<Addr>> {
        let mut addrs = match spec {
            BreakSpec::Function(name) => self.resolve_function(name)?,
            BreakSpec::FileLine { file, line } => self.resolve_line(file, *line)?,
            BreakSpec::Address(addr) => vec![*addr],
        };
        addrs.sort_unstable();
        addrs.dedup();
        Ok(addrs)
    }

    fn resolve_function(&self, name: &str) -> Result<Vec<Addr>> {
        let program = &self.debug.program;
        let subs: Vec<&Subprogram> = match name.rsplit_once('.') {
            None => program.subprograms_named(name).collect(),
            Some((class, method)) => {
                let method_symbol = format!(
                    "lo_method_{}_{class}_{}_{method}",
                    class.len(),
                    method.len()
                );
                let ctor_prefix = format!("lo_ctor_{}_{class}_", class.len());
                program
                    .subprograms_named(method)
                    .filter(|s| {
                        self.function_symbol_at(s.low_pc).is_some_and(|sym| {
                            sym == method_symbol
                                || (method == class && sym.starts_with(&ctor_prefix))
                        })
                    })
                    .collect()
            }
        };
        if subs.is_empty() {
            return Err(Error::Eval(format!("Function \"{name}\" not defined.")));
        }
        Ok(subs.into_iter().map(|s| self.after_prologue(s)).collect())
    }

    fn function_symbol_at(&self, addr: Addr) -> Option<&str> {
        self.symbols
            .iter()
            .find(|s| s.kind == SymbolKind::Func && s.value == addr)
            .map(|s| s.name.as_str())
    }

    /// The first address after `sub`'s prologue: its `prologue_end` row
    /// (§9.3), else its second row, else `low_pc`.
    pub(super) fn after_prologue(&self, sub: &Subprogram) -> Addr {
        let mut rows = self.rows_in(sub);
        if let Some(row) = rows.clone().find(|r| r.prologue_end) {
            return row.address;
        }
        rows.find(|r| r.address > sub.low_pc)
            .map_or(sub.low_pc, |r| r.address)
    }

    fn rows_in<'a>(&'a self, sub: &'a Subprogram) -> impl Iterator<Item = &'a LineRow> + Clone {
        self.debug
            .lines
            .rows
            .iter()
            .filter(move |r| !r.end_sequence && sub.low_pc <= r.address && r.address < sub.high_pc)
    }

    fn resolve_line(&self, file: &str, line: u32) -> Result<Vec<Addr>> {
        let lines = &self.debug.lines;
        let statement_rows = || {
            lines.rows.iter().filter(|r| {
                r.is_stmt && !r.end_sequence && lines.file_base_name(r) == base_name(file)
            })
        };
        // A line with no code slides forward to the next line that has some.
        let target = statement_rows()
            .map(|r| r.line)
            .filter(|&l| l >= line)
            .min()
            .ok_or_else(|| Error::Eval(format!("No line {line} in file \"{file}\".")))?;

        // One location per function: its lowest-addressed row for the line.
        let mut per_function: BTreeMap<Addr, &Subprogram> = BTreeMap::new();
        let mut best: BTreeMap<Addr, Addr> = BTreeMap::new();
        for row in statement_rows().filter(|r| r.line == target) {
            let Some(sub) = self.debug.program.subprogram_containing(row.address) else {
                continue;
            };
            per_function.insert(sub.low_pc, sub);
            best.entry(sub.low_pc)
                .and_modify(|a| *a = (*a).min(row.address))
                .or_insert(row.address);
        }
        if best.is_empty() {
            return Err(Error::Eval(format!("No line {line} in file \"{file}\".")));
        }
        Ok(best
            .into_iter()
            .map(|(low_pc, addr)| {
                if addr == low_pc {
                    self.after_prologue(per_function[&low_pc])
                } else {
                    addr
                }
            })
            .collect())
    }
}
