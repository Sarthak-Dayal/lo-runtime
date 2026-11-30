# Testing the debugger on a real x86-64 Linux machine

The live parts of `lo-debugger` (ptrace, `int3`, single-step, debug-register
watchpoints) only run on x86-64 Linux. The course host or any x86-64 Linux box
is the real oracle. The `lo-x86` Lima VM on an Apple Silicon Mac emulates the
CPU in software (QEMU TCG) and has known gaps (see the last section).

## 1. Get the code onto the machine

Commit and push your branch from your laptop first, then on the Linux machine:

```sh
# Rust, if `cargo --version` fails (no root needed):
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
source ~/.cargo/env

git clone <repo URL> lo-runtime        # or, in an existing clone: git fetch
cd lo-runtime
git switch <your branch>
cd debugger
```

You need a C linker (`cc`) for the build. Most course machines have one; if
`cargo build` complains about a missing linker, install `build-essential`
(Ubuntu/Debian) or ask the host's admin.

## 2. Run every test, including the hardware-only ones

```sh
cargo test -- --include-ignored
```

Two tests are `#[ignore]`d everywhere else and only run with that flag:

| Test | Checks |
|---|---|
| `hardware_breakpoint_reports_its_slot` (`tests/live_process.rs`) | A dr0 execute breakpoint stops with the right slot in dr6, and dr6 is cleared after |
| `a_watched_write_during_a_step_is_reported` (`tests/live_engine.rs`) | A watched write made by a single-stepped instruction is reported (dr6 = BS + B0). This is the case that freezes QEMU; passing here confirms that hang was QEMU's, not ours |

If anything fails, keep the `---- <test name> stdout ----` block from the
output.

## 3. Try the debugger by hand on the fixture

The checked-in fixture is not executable, so copy it first:

```sh
cargo build
cp tests/fixtures/metadata.elf /tmp/metadata && chmod +x /tmp/metadata

./target/debug/lo-debugger /tmp/metadata     # interactive; Ctrl-D or `quit` to leave
```

At the prompt, try for example:
- `break Child.same`, `run`, `backtrace`
- `info locals`, `print other`
- `next`, `watch this.enabled`, `continue`

Batch mode (how grading runs) reads a script and prints the transcript:

```sh
printf 'break metadata.lo:29\nrun\nwatch ready\ncontinue\ndelete 2\ncontinue\n' > /tmp/w.gdb
./target/debug/lo-debugger --batch /tmp/w.gdb /tmp/metadata
```

The source the fixture was built from is `tests/fixtures/metadata.lo`.

## 4. Optional: compare against real gdb

gdb is the grading oracle. If it is installed, run the same script through it:

```sh
gdb -batch -x /tmp/w.gdb /tmp/metadata
```

gdb's output format differs from our transcript grammar, but the `file:line`
where each stop happens, and the values printed, should match ours. The
stepping rules (D6) and the watchpoint write-site line are the ones most
worth checking this way.

## Troubleshooting

- **`ptrace` fails with "Operation not permitted"**: the machine restricts
  tracing. Check `cat /proc/sys/kernel/yama/ptrace_scope`. The debugger traces
  its own child, which works at the usual setting of 1. A value of 3 blocks
  all tracing and needs the admin.
- **Running under the `lo-x86` Lima VM instead:**
  - The home-directory mount serves stale file contents, so copy the source
    in fresh before each build rather than building from the mount.
  - Never single-step a watched write: QEMU's emulated CPU hangs and freezes
    the whole VM (`limactl stop -f lo-x86 && limactl start lo-x86` recovers).
    The default test run skips that case for this reason.
  - A forced VM stop can leave a truncated binary that cargo thinks is up to
    date ("Exec format error"). Delete the target directory and rebuild.
