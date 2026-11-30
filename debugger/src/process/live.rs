//! ptrace-backed debuggee, Linux x86-64 only. **Owner: Rahik (P4.7).**
//! Agent context §6; Brand ch. 3, 5, 8, 10.
//!
//! - **Launch** ([`LiveLauncher::launch`]): everything that allocates or can
//!   fail softly (C strings, opening the redirect files, an exec-error pipe)
//!   happens in the parent before `fork`. The child does only
//!   async-signal-safe calls: `personality(ADDR_NO_RANDOMIZE)`,
//!   `ptrace(PTRACE_TRACEME)`, `dup2` of stdin/stdout/stderr, `execv`. A
//!   fixed-address ELF can still launch if disabling ASLR returns `EPERM`.
//!   On a launch failure, the child writes `errno` to the close-on-exec
//!   pipe and `_exit`s so the parent can report the error.
//!   The parent then `waitpid`s for the post-exec SIGTRAP and sets
//!   `PTRACE_O_EXITKILL` so the debuggee dies with the debugger.
//! - **Memory**: `PTRACE_PEEKDATA`/`POKEDATA`, one aligned 8-byte word at a
//!   time; partial words are read-modify-written. POKEDATA can write to
//!   read-only text pages, which is how `int3` gets planted.
//! - **Registers**: `PTRACE_GETREGS`/`SETREGS`. `set_regs` re-reads the full
//!   `user_regs_struct` first so segment registers and `orig_rax` are kept.
//! - **Debug registers**: `PTRACE_PEEKUSER`/`POKEUSER` at
//!   `offsetof(struct user, u_debugreg) + 8 * i`.
//! - **Stops** ([`LiveProcess::wait`]): see the table on that method.
//!
//! Dropping a live process kills it. A `LiveProcess` is not `Send`: every
//! ptrace request must come from the thread that launched it.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::marker::PhantomData;
use std::mem::{offset_of, MaybeUninit};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

use super::{Launcher, Memory, Process, Regs, StopReason};
use crate::elf::ElfFile;
use crate::error::{Error, Result};
use crate::model::Addr;

#[derive(Clone, Debug)]
pub struct LaunchOptions {
    pub program: PathBuf,
    /// Arguments after `argv[0]` (which is `program`).
    pub args: Vec<String>,
    /// Where the debuggee's stdout and stderr go (D5); `None` = `/dev/null`.
    pub output: Option<PathBuf>,
    /// The debuggee's stdin; `None` = `/dev/null`.
    pub stdin: Option<PathBuf>,
}

pub struct LiveLauncher(pub LaunchOptions);

pub struct LiveProcess {
    pid: libc::pid_t,
    /// Set once `wait` has reported an exit; nothing may touch the pid after.
    exited: bool,
    /// A non-SIGTRAP signal the debuggee stopped with. The next resume
    /// delivers it, as gdb does, so a SIGSEGV kills the debuggee instead of
    /// re-faulting forever.
    pending_signal: Option<i32>,
    /// ptrace only accepts requests from the tracer thread (the one that
    /// forked), so a `LiveProcess` must stay on that thread: not `Send`.
    _tracer_thread: PhantomData<*const ()>,
}

const DR6: usize = 6;
/// dr6 B0–B3: which debug-register slot fired.
const DR6_SLOT_BITS: u64 = 0xf;

/// The last OS error as a [`Error::Process`] naming the failing call.
fn os_error(what: &str) -> Error {
    Error::Process(format!("{what}: {}", io::Error::last_os_error()))
}

fn cstring(s: &OsStr) -> Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| Error::Process(format!("{s:?} contains a NUL byte")))
}

fn open_or_null(path: Option<&PathBuf>, write: bool) -> Result<File> {
    let path = path.map_or_else(|| PathBuf::from("/dev/null"), PathBuf::clone);
    let file = if write {
        File::create(&path)
    } else {
        File::open(&path)
    };
    file.map_err(|e| Error::Process(format!("open {}: {e}", path.display())))
}

/// A pipe whose ends close on exec.
fn cloexec_pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is a valid two-element buffer for pipe2 to fill.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(os_error("pipe2"));
    }
    // SAFETY: pipe2 succeeded, so both fds are open and owned by us alone.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

impl Launcher for LiveLauncher {
    type Proc = LiveProcess;

    fn launch(&mut self) -> Result<LiveProcess> {
        let opts = &self.0;
        let path = cstring(opts.program.as_os_str())?;
        let mut argv_owned = vec![path.clone()];
        for arg in &opts.args {
            argv_owned.push(cstring(OsStr::new(arg))?);
        }
        let mut argv: Vec<*const libc::c_char> = argv_owned.iter().map(|a| a.as_ptr()).collect();
        argv.push(ptr::null());

        let stdin = open_or_null(opts.stdin.as_ref(), false)?;
        let output = open_or_null(opts.output.as_ref(), true)?;
        let (err_read, err_write) = cloexec_pipe()?;

        // The engine uses ELF and DWARF addresses directly. ET_EXEC keeps
        // those addresses valid even when the stack and heap are randomized.
        let allow_aslr = opts.program.is_file()
            && ElfFile::open(&opts.program).is_ok_and(|elf| elf.elf_type == libc::ET_EXEC);

        // SAFETY: the child runs only async-signal-safe calls on data that was
        // fully prepared above, then execs or `_exit`s.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(os_error("fork"));
        }
        if pid == 0 {
            // SAFETY: child side of fork; see the module doc.
            unsafe {
                child_exec(
                    &path,
                    &argv,
                    stdin.as_raw_fd(),
                    output.as_raw_fd(),
                    err_write.as_raw_fd(),
                    allow_aslr,
                )
            }
        }

        // Parent. Close our copy of the write end so the read below sees EOF
        // once exec succeeds (the child's copy closes on exec).
        drop(err_write);
        let mut proc = LiveProcess {
            pid,
            exited: false,
            pending_signal: None,
            _tracer_thread: PhantomData,
        };
        if let Some(errno) = read_exec_errno(err_read)? {
            // The child has `_exit`ed; reap it.
            let _ = proc.waitpid();
            proc.exited = true;
            return Err(Error::Process(format!(
                "exec {}: {}",
                opts.program.display(),
                io::Error::from_raw_os_error(errno)
            )));
        }

        match proc.waitpid()? {
            status if libc::WIFSTOPPED(status) && libc::WSTOPSIG(status) == libc::SIGTRAP => {}
            status => {
                proc.exited = libc::WIFEXITED(status) || libc::WIFSIGNALED(status);
                return Err(Error::Process(format!(
                    "expected the post-exec SIGTRAP, got wait status {status:#x}"
                )));
            }
        }
        proc.ptrace(
            libc::PTRACE_SETOPTIONS,
            0,
            libc::PTRACE_O_EXITKILL as usize,
            "PTRACE_SETOPTIONS",
        )?;
        Ok(proc)
    }
}

/// Child side of the fork. Never returns.
///
/// # Safety
/// Must only be called in the child of `fork`. Every pointer must stay valid,
/// which holds because the parent's memory image is copied.
unsafe fn child_exec(
    path: &CString,
    argv: &[*const libc::c_char],
    stdin: RawFd,
    output: RawFd,
    err_pipe: RawFd,
    allow_aslr: bool,
) -> ! {
    let aslr_disabled = libc::personality(libc::ADDR_NO_RANDOMIZE as libc::c_ulong) != -1;
    let can_launch = aslr_disabled || (allow_aslr && *libc::__errno_location() == libc::EPERM);
    let ok = can_launch
        && libc::ptrace(libc::PTRACE_TRACEME, 0, ptr::null_mut::<libc::c_void>(), 0) == 0
        && libc::dup2(stdin, 0) != -1
        && libc::dup2(output, 1) != -1
        && libc::dup2(output, 2) != -1;
    if ok {
        libc::execv(path.as_ptr(), argv.as_ptr());
    }
    // Something failed: report errno to the parent and exit.
    let errno = *libc::__errno_location();
    let bytes = errno.to_ne_bytes();
    libc::write(err_pipe, bytes.as_ptr().cast(), bytes.len());
    libc::_exit(127)
}

/// `Some(errno)` if the child reported an exec failure, `None` on EOF
/// (exec succeeded and closed the pipe).
fn read_exec_errno(pipe: OwnedFd) -> Result<Option<i32>> {
    let mut buf = [0u8; 4];
    loop {
        // SAFETY: reading into a valid 4-byte buffer from an fd we own.
        let n = unsafe { libc::read(pipe.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        match n {
            0 => return Ok(None),
            4 => return Ok(Some(i32::from_ne_bytes(buf))),
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
            -1 => return Err(os_error("read exec-error pipe")),
            _ => return Err(Error::Process("short read from exec-error pipe".into())),
        }
    }
}

impl LiveProcess {
    pub fn pid(&self) -> libc::pid_t {
        self.pid
    }

    /// A ptrace request whose result is only success or failure.
    fn ptrace(&self, request: libc::c_uint, addr: usize, data: usize, what: &str) -> Result<i64> {
        self.check_alive()?;
        // SAFETY: requests issued here take integer addr/data arguments, or
        // pointers the caller keeps valid for the call.
        let r = unsafe {
            libc::ptrace(
                request,
                self.pid,
                addr as *mut libc::c_void,
                data as *mut libc::c_void,
            )
        };
        if r == -1 {
            return Err(os_error(what));
        }
        Ok(r)
    }

    /// A PEEK request: -1 is a valid result, so errno decides failure.
    fn peek(&self, request: libc::c_uint, addr: usize, what: &str) -> Result<u64> {
        self.check_alive()?;
        // SAFETY: clearing errno and issuing a PEEK with an integer address.
        let r = unsafe {
            *libc::__errno_location() = 0;
            libc::ptrace(
                request,
                self.pid,
                addr as *mut libc::c_void,
                ptr::null_mut::<libc::c_void>(),
            )
        };
        // SAFETY: reading this thread's errno.
        if r == -1 && unsafe { *libc::__errno_location() } != 0 {
            return Err(os_error(what));
        }
        Ok(r as u64)
    }

    fn check_alive(&self) -> Result<()> {
        if self.exited {
            return Err(Error::Process("the debuggee has exited".into()));
        }
        Ok(())
    }

    fn waitpid(&self) -> Result<libc::c_int> {
        let mut status = 0;
        loop {
            // SAFETY: waiting on our own child with a valid status pointer.
            let r = unsafe { libc::waitpid(self.pid, &mut status, libc::__WALL) };
            if r == self.pid {
                return Ok(status);
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(os_error("waitpid"));
            }
        }
    }

    fn read_word(&self, addr: Addr) -> Result<u64> {
        self.peek(libc::PTRACE_PEEKDATA, addr as usize, "PTRACE_PEEKDATA")
            .map_err(|e| Error::Process(format!("read {addr:#x}: {e}")))
    }

    fn write_word(&self, addr: Addr, word: u64) -> Result<()> {
        self.ptrace(
            libc::PTRACE_POKEDATA,
            addr as usize,
            word as usize,
            "PTRACE_POKEDATA",
        )
        .map_err(|e| Error::Process(format!("write {addr:#x}: {e}")))?;
        Ok(())
    }

    fn raw_regs(&self) -> Result<libc::user_regs_struct> {
        let mut raw = MaybeUninit::<libc::user_regs_struct>::uninit();
        self.ptrace(
            libc::PTRACE_GETREGS,
            0,
            raw.as_mut_ptr() as usize,
            "PTRACE_GETREGS",
        )?;
        // SAFETY: GETREGS succeeded, so the kernel filled the struct.
        Ok(unsafe { raw.assume_init() })
    }

    fn signal_for_resume(&mut self) -> usize {
        self.pending_signal.take().unwrap_or(0) as usize
    }

    /// Classify a SIGTRAP by `si_code` (agent context §6.2).
    fn classify_trap(&mut self) -> Result<StopReason> {
        let mut info = MaybeUninit::<libc::siginfo_t>::uninit();
        self.ptrace(
            libc::PTRACE_GETSIGINFO,
            0,
            info.as_mut_ptr() as usize,
            "PTRACE_GETSIGINFO",
        )?;
        // SAFETY: GETSIGINFO succeeded, so the kernel filled the struct.
        let code = unsafe { info.assume_init() }.si_code;
        match code {
            // int3 reports SI_KERNEL on x86-64, not TRAP_BRKPT.
            libc::SI_KERNEL | libc::TRAP_BRKPT => Ok(StopReason::SoftwareBreak),
            // Both come from a debug exception; dr6 says which. A step that
            // also triggers a watchpoint is reported as TRAP_TRACE, so check
            // dr6 for TRAP_TRACE too, or that watch hit would be lost.
            libc::TRAP_TRACE | libc::TRAP_HWBKPT => {
                let dr6 = self.debug_reg(DR6)?;
                // The processor never clears dr6; clear it so the next hit
                // reads clean.
                self.set_debug_reg(DR6, 0)?;
                if dr6 & DR6_SLOT_BITS != 0 {
                    Ok(StopReason::HardwareBreak { dr6 })
                } else {
                    Ok(StopReason::SingleStep)
                }
            }
            // A SIGTRAP sent by kill(2) or similar: an ordinary signal.
            _ => {
                self.pending_signal = Some(libc::SIGTRAP);
                Ok(StopReason::Signal(libc::SIGTRAP))
            }
        }
    }
}

impl Memory for LiveProcess {
    fn read(&mut self, addr: Addr, buf: &mut [u8]) -> Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let at = addr + done as u64;
            let word_addr = at & !7;
            let skip = (at - word_addr) as usize;
            let bytes = self.read_word(word_addr)?.to_le_bytes();
            let n = (8 - skip).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&bytes[skip..skip + n]);
            done += n;
        }
        Ok(())
    }
}

impl Process for LiveProcess {
    fn write(&mut self, addr: Addr, bytes: &[u8]) -> Result<()> {
        let mut done = 0;
        while done < bytes.len() {
            let at = addr + done as u64;
            let word_addr = at & !7;
            let skip = (at - word_addr) as usize;
            let n = (8 - skip).min(bytes.len() - done);
            let mut word = if n == 8 {
                [0; 8]
            } else {
                self.read_word(word_addr)?.to_le_bytes()
            };
            word[skip..skip + n].copy_from_slice(&bytes[done..done + n]);
            self.write_word(word_addr, u64::from_le_bytes(word))?;
            done += n;
        }
        Ok(())
    }

    fn regs(&mut self) -> Result<Regs> {
        let r = self.raw_regs()?;
        Ok(Regs {
            rax: r.rax,
            rbx: r.rbx,
            rcx: r.rcx,
            rdx: r.rdx,
            rsi: r.rsi,
            rdi: r.rdi,
            rbp: r.rbp,
            rsp: r.rsp,
            r8: r.r8,
            r9: r.r9,
            r10: r.r10,
            r11: r.r11,
            r12: r.r12,
            r13: r.r13,
            r14: r.r14,
            r15: r.r15,
            rip: r.rip,
            eflags: r.eflags,
        })
    }

    fn set_regs(&mut self, regs: &Regs) -> Result<()> {
        let mut r = self.raw_regs()?;
        r.rax = regs.rax;
        r.rbx = regs.rbx;
        r.rcx = regs.rcx;
        r.rdx = regs.rdx;
        r.rsi = regs.rsi;
        r.rdi = regs.rdi;
        r.rbp = regs.rbp;
        r.rsp = regs.rsp;
        r.r8 = regs.r8;
        r.r9 = regs.r9;
        r.r10 = regs.r10;
        r.r11 = regs.r11;
        r.r12 = regs.r12;
        r.r13 = regs.r13;
        r.r14 = regs.r14;
        r.r15 = regs.r15;
        r.rip = regs.rip;
        r.eflags = regs.eflags;
        self.ptrace(
            libc::PTRACE_SETREGS,
            0,
            &r as *const _ as usize,
            "PTRACE_SETREGS",
        )?;
        Ok(())
    }

    fn debug_reg(&mut self, i: usize) -> Result<u64> {
        let offset = debug_reg_offset(i)?;
        self.peek(
            libc::PTRACE_PEEKUSER,
            offset,
            "PTRACE_PEEKUSER (debug register)",
        )
    }

    fn set_debug_reg(&mut self, i: usize, value: u64) -> Result<()> {
        let offset = debug_reg_offset(i)?;
        self.ptrace(
            libc::PTRACE_POKEUSER,
            offset,
            value as usize,
            "PTRACE_POKEUSER (debug register)",
        )?;
        Ok(())
    }

    fn cont(&mut self) -> Result<()> {
        let sig = self.signal_for_resume();
        self.ptrace(libc::PTRACE_CONT, 0, sig, "PTRACE_CONT")?;
        Ok(())
    }

    fn single_step(&mut self) -> Result<()> {
        let sig = self.signal_for_resume();
        self.ptrace(libc::PTRACE_SINGLESTEP, 0, sig, "PTRACE_SINGLESTEP")?;
        Ok(())
    }

    /// Wait for the next stop and classify it:
    ///
    /// | wait status / `si_code` | [`StopReason`] |
    /// |---|---|
    /// | exited | `Exited(code)` |
    /// | killed by signal | `Signaled(sig)` |
    /// | SIGTRAP, `SI_KERNEL` (int3) | `SoftwareBreak`; pc = breakpoint + 1 |
    /// | SIGTRAP, `TRAP_TRACE` / `TRAP_HWBKPT`, dr6 slot bit set | `HardwareBreak { dr6 }` (dr6 is then cleared) |
    /// | SIGTRAP, `TRAP_TRACE`, no slot bit | `SingleStep` |
    /// | any other signal | `Signal(sig)`, delivered on the next resume |
    fn wait(&mut self) -> Result<StopReason> {
        let status = self.waitpid()?;
        if libc::WIFEXITED(status) {
            self.exited = true;
            return Ok(StopReason::Exited(libc::WEXITSTATUS(status)));
        }
        if libc::WIFSIGNALED(status) {
            self.exited = true;
            return Ok(StopReason::Signaled(libc::WTERMSIG(status)));
        }
        if !libc::WIFSTOPPED(status) {
            return Err(Error::Process(format!(
                "unexpected wait status {status:#x}"
            )));
        }
        match libc::WSTOPSIG(status) {
            libc::SIGTRAP => self.classify_trap(),
            sig => {
                self.pending_signal = Some(sig);
                Ok(StopReason::Signal(sig))
            }
        }
    }
}

fn debug_reg_offset(i: usize) -> Result<usize> {
    if i >= 8 || i == 4 || i == 5 {
        return Err(Error::Process(format!("no debug register dr{i}")));
    }
    Ok(offset_of!(libc::user, u_debugreg) + 8 * i)
}

impl Drop for LiveProcess {
    fn drop(&mut self) {
        if !self.exited {
            // SAFETY: killing and reaping our own traced child.
            unsafe {
                libc::kill(self.pid, libc::SIGKILL);
                let mut status = 0;
                libc::waitpid(self.pid, &mut status, libc::__WALL);
            }
        }
    }
}
