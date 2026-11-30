//! End-to-end batch runs of the real `metadata` fixture under ptrace (P4.9).
//! Linux x86-64 only; runs in CI and in the `lo-x86` VM.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use lo_debugger::process::live::{LaunchOptions, LiveLauncher};

/// The checked-in fixture is not executable (mode 644), and the source tree
/// may be read-only, so run a private executable copy.
fn fixture_copy(test: &str) -> PathBuf {
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/metadata.elf");
    let dst = std::env::temp_dir().join(format!("lo-dbg-{}-{test}", std::process::id()));
    std::fs::copy(src, &dst).unwrap();
    std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)).unwrap();
    dst
}

fn batch(test: &str, script: &str) -> String {
    let program = fixture_copy(test);
    let launcher = LiveLauncher(LaunchOptions {
        program: program.clone(),
        args: vec![],
        output: None,
        stdin: None,
    });
    let out = lo_debugger::run_batch(launcher, &program, script).unwrap();
    let _ = std::fs::remove_file(program);
    out
}

#[test]
fn runs_to_exit_without_breakpoints() {
    // Main.main returns base.id() = Base's count = 7.
    assert_eq!(batch("exit", "run\n"), "Debuggee exited with code 7\n");
}

#[test]
fn function_line_and_method_breakpoints_hit_in_order() {
    let script = "\
break main
break metadata.lo:30
break Child.reset
run
continue
continue
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:27 (main)
Breakpoint 2 at metadata.lo:30 (main)
Breakpoint 3 at metadata.lo:16 (reset)
Hit breakpoint 1: metadata.lo:27
Hit breakpoint 2: metadata.lo:30
Hit breakpoint 3: metadata.lo:16
Debuggee exited with code 7
";
    assert_eq!(batch("order", script), golden);
}

#[test]
fn a_breakpoint_hit_on_every_call_and_deleted_midway() {
    // Child.text runs once (line 31); Base.id once (line 33). Deleting 1 at
    // its first hit means line 33's breakpoint is the next stop.
    let script = "\
break Child.text
break metadata.lo:33
run
delete 1
continue
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:17 (text)
Breakpoint 2 at metadata.lo:33 (main)
Hit breakpoint 1: metadata.lo:17
Hit breakpoint 2: metadata.lo:33
Debuggee exited with code 7
";
    assert_eq!(batch("delete", script), golden);
}
