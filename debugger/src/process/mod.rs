//! The process interface (D9). **Owner: Rahik (P4.7).** Graded in code
//! review: the engine never calls ptrace directly, only this trait, so the
//! batch engine is testable on macOS against [`mock::MockProcess`].
//!
//! [`Memory`], [`Process`], [`StopReason`] and [`Regs`] are **shared
//! contract** ([`crate::value`] renders through `&mut dyn Memory`).

pub mod mock;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod live;

use crate::error::Result;
use crate::model::{dwarf_reg, Addr};

/// Read access to debuggee memory. All multi-byte reads are little-endian.
pub trait Memory {
    fn read(&mut self, addr: Addr, buf: &mut [u8]) -> Result<()>;

    fn read_u8(&mut self, addr: Addr) -> Result<u8> {
        let mut b = [0; 1];
        self.read(addr, &mut b)?;
        Ok(b[0])
    }
    fn read_u32(&mut self, addr: Addr) -> Result<u32> {
        let mut b = [0; 4];
        self.read(addr, &mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn read_i32(&mut self, addr: Addr) -> Result<i32> {
        Ok(self.read_u32(addr)? as i32)
    }
    fn read_u64(&mut self, addr: Addr) -> Result<u64> {
        let mut b = [0; 8];
        self.read(addr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
}

/// Why the debuggee stopped. `wait` classifies SIGTRAPs with
/// `PTRACE_GETSIGINFO` (agent context §6.2): `SI_KERNEL` → software break
/// (an x86-64 quirk; not `TRAP_BRKPT`), `TRAP_TRACE` → single step,
/// `TRAP_HWBKPT` → hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// `int3` executed; the pc is one past the breakpoint byte.
    SoftwareBreak,
    SingleStep,
    /// A debug-register hit; `dr6` says which slot fired.
    HardwareBreak {
        dr6: u64,
    },
    Exited(i32),
    /// Killed by a signal.
    Signaled(i32),
    /// Stopped by a non-SIGTRAP signal (e.g. SIGSEGV).
    Signal(i32),
}

/// The general-purpose registers the debugger uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Regs {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub eflags: u64,
}

impl Regs {
    /// Register by DWARF number (CFI); 16 is the return-address column (rip).
    pub fn dwarf(&self, reg: u16) -> Option<u64> {
        let mut copy = *self;
        copy.dwarf_slot(reg).map(|v| *v)
    }

    pub fn set_dwarf(&mut self, reg: u16, value: u64) -> Option<()> {
        *self.dwarf_slot(reg)? = value;
        Some(())
    }

    fn dwarf_slot(&mut self, reg: u16) -> Option<&mut u64> {
        Some(match reg {
            dwarf_reg::RAX => &mut self.rax,
            dwarf_reg::RDX => &mut self.rdx,
            dwarf_reg::RCX => &mut self.rcx,
            dwarf_reg::RBX => &mut self.rbx,
            dwarf_reg::RSI => &mut self.rsi,
            dwarf_reg::RDI => &mut self.rdi,
            dwarf_reg::RBP => &mut self.rbp,
            dwarf_reg::RSP => &mut self.rsp,
            8 => &mut self.r8,
            9 => &mut self.r9,
            10 => &mut self.r10,
            11 => &mut self.r11,
            12 => &mut self.r12,
            13 => &mut self.r13,
            14 => &mut self.r14,
            15 => &mut self.r15,
            dwarf_reg::RA => &mut self.rip,
            _ => return None,
        })
    }

    /// Register by script name (`$rax` → `"rax"`).
    pub fn by_name(&self, name: &str) -> Option<u64> {
        let mut copy = *self;
        copy.name_slot(name).map(|v| *v)
    }

    /// Set a register by script name (`set var $rax = 42`).
    pub fn set_by_name(&mut self, name: &str, value: u64) -> Option<()> {
        *self.name_slot(name)? = value;
        Some(())
    }

    fn name_slot(&mut self, name: &str) -> Option<&mut u64> {
        Some(match name {
            "rax" => &mut self.rax,
            "rbx" => &mut self.rbx,
            "rcx" => &mut self.rcx,
            "rdx" => &mut self.rdx,
            "rsi" => &mut self.rsi,
            "rdi" => &mut self.rdi,
            "rbp" => &mut self.rbp,
            "rsp" => &mut self.rsp,
            "r8" => &mut self.r8,
            "r9" => &mut self.r9,
            "r10" => &mut self.r10,
            "r11" => &mut self.r11,
            "r12" => &mut self.r12,
            "r13" => &mut self.r13,
            "r14" => &mut self.r14,
            "r15" => &mut self.r15,
            "rip" | "pc" => &mut self.rip,
            "eflags" => &mut self.eflags,
            _ => return None,
        })
    }
}

/// A stopped debuggee. Every method except `wait` requires the debuggee to
/// be stopped.
pub trait Process: Memory {
    fn write(&mut self, addr: Addr, bytes: &[u8]) -> Result<()>;
    fn regs(&mut self) -> Result<Regs>;
    fn set_regs(&mut self, regs: &Regs) -> Result<()>;
    /// dr0..dr7 (`i` in 0..8; 4 and 5 are reserved).
    fn debug_reg(&mut self, i: usize) -> Result<u64>;
    fn set_debug_reg(&mut self, i: usize, value: u64) -> Result<()>;
    fn cont(&mut self) -> Result<()>;
    fn single_step(&mut self) -> Result<()>;
    fn wait(&mut self) -> Result<StopReason>;
}

/// Starts a fresh debuggee for `run`. The live launcher forks, sets
/// `personality(ADDR_NO_RANDOMIZE)`, `PTRACE_TRACEME`, redirects the child's
/// stdout/stderr (D5), `execv`s, and waits for the post-exec SIGTRAP.
pub trait Launcher {
    type Proc: Process;
    fn launch(&mut self) -> Result<Self::Proc>;
}
