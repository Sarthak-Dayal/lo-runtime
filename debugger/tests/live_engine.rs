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

#[test]
fn print_and_info_locals_in_a_method_and_in_main() {
    // In Child.same: `d` is the 8th argument (with `this`), so stack-passed;
    // `other` is declared Base but prints its dynamic class, inherited
    // `count` first. At line 30 `ready = true` has not run yet.
    let script = "\
break metadata.lo:30
break Child.same
run
info locals
print this.label
print other
print flag
print text
print a
print d
print this.next
set var this.next = other
print this.next
set var this.next = 0
continue
info locals
print child.label
print base
print leaf.value
print *(int*)((char*)leaf + 16)
print child.count
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:30 (main)
Breakpoint 2 at metadata.lo:13 (same)
Hit breakpoint 2: metadata.lo:13
unused0 = 0
unused1 = 0
unused2 = 0
unused3 = 0
unused4 = 0
unused5 = 0
unused6 = 0
unused7 = 0
this.label = \"debug\"
other = Child@<heap> (count = 7, enabled = true, label = \"debug\", next = null)
flag = true
text = \"\"
a = 1
d = 4
this.next = null
this.next = Child@<heap> (count = 7, enabled = true, label = \"debug\", next = Child@<heap>)
Hit breakpoint 1: metadata.lo:30
child = Child@<heap> (count = 7, enabled = true, label = \"debug\", next = null)
base = Child@<heap> (count = 7, enabled = true, label = \"debug\", next = null)
leaf = Leaf@<heap> (value = 35)
ready = false
text = \"\"
child.label = \"debug\"
base = Child@<heap> (count = 7, enabled = true, label = \"debug\", next = null)
leaf.value = 35
*(int*)((char*)leaf + 16) = 35
child.count = 7
Debuggee exited with code 7
";
    assert_eq!(batch("print", script), golden);
}

#[test]
fn set_var_and_x_change_the_running_program() {
    // main returns base.id() = the count of the object child and base share,
    // so the exit code shows the field write reached the real process.
    let script = "\
break metadata.lo:30
run
set var child.count = 42
set var leaf.value = 99
x/1dw ((char*)leaf + 16)
set var *(int*)((char*)leaf + 16) = 5
print leaf.value
set var ready = 1
print ready
set var $rax = 42
print $rax
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:30 (main)
Hit breakpoint 1: metadata.lo:30
((char*)leaf + 16) = 99
leaf.value = 5
ready = true
$rax = 42
Debuggee exited with code 42
";
    assert_eq!(batch("setvar", script), golden);
}

#[test]
fn backtrace_through_constructors_and_methods() {
    // main -> new Child() (line 27) -> super() (line 9) -> Base(); then
    // Child.same from line 28 (ARGS omit `this`, references are <heap>, d is
    // stack-passed), main alone at 30, and Base.id from line 33.
    let script = "\
break Base.Base
break Child.same
break Base.id
break metadata.lo:30
run
backtrace
continue
backtrace
continue
backtrace
continue
backtrace
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:4 (Base)
Breakpoint 2 at metadata.lo:13 (same)
Breakpoint 3 at metadata.lo:6 (id)
Breakpoint 4 at metadata.lo:30 (main)
Hit breakpoint 1: metadata.lo:4
#0  Base () at metadata.lo:4
#1  Child () at metadata.lo:9
#2  main () at metadata.lo:27
Hit breakpoint 2: metadata.lo:13
#0  same (other=<heap>, flag=true, text=<heap>, a=1, b=2, c=3, d=4) at metadata.lo:13
#1  main () at metadata.lo:28
Hit breakpoint 4: metadata.lo:30
#0  main () at metadata.lo:30
Hit breakpoint 3: metadata.lo:6
#0  id () at metadata.lo:6
#1  main () at metadata.lo:33
Debuggee exited with code 7
";
    assert_eq!(batch("backtrace", script), golden);
}

#[test]
fn step_next_and_stepi_follow_calls_and_returns() {
    // next over a call; step into Child.same (stops on its first statement);
    // next over out.print_string; next out of `return` lands mid-line 28 in
    // main and runs on to line 29; next over `new Leaf(35)` (an implicit
    // constructor with no lines); stepi stays on line 31; step into
    // Child.text and back out to line 32.
    let script = "\
break metadata.lo:27
run
next
step
backtrace
next
next
next
step
stepi
step
step
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:27 (main)
Hit breakpoint 1: metadata.lo:27
Stopped: metadata.lo:28
Stopped: metadata.lo:13
#0  same (other=<heap>, flag=true, text=<heap>, a=1, b=2, c=3, d=4) at metadata.lo:13
#1  main () at metadata.lo:28
Stopped: metadata.lo:14
Stopped: metadata.lo:29
Stopped: metadata.lo:30
Stopped: metadata.lo:31
Stopped: metadata.lo:31
Stopped: metadata.lo:17
Stopped: metadata.lo:32
Debuggee exited with code 7
";
    assert_eq!(batch("step", script), golden);
}

#[test]
fn a_step_that_reaches_a_breakpoint_reports_the_hit() {
    let script = "\
break metadata.lo:27
break metadata.lo:28
run
next
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:27 (main)
Breakpoint 2 at metadata.lo:28 (main)
Hit breakpoint 1: metadata.lo:27
Hit breakpoint 2: metadata.lo:28
Debuggee exited with code 7
";
    assert_eq!(batch("step-bp", script), golden);
}

#[test]
fn watchpoints_report_changes_at_the_write_site() {
    // count is inherited and written in Base() (line 4, reached by super());
    // label is a reference field, so its write happens inside the runtime's
    // write barrier and is reported at the calling line. `ready` is written
    // by the very instruction the line-30 breakpoint sits on.
    let script = "\
break Child.Child
run
watch this.count
watch this.enabled
continue
continue
delete 2
delete 3
watch this.label
continue
delete 4
break metadata.lo:30
continue
watch ready
continue
delete 6
continue
";
    let golden = "\
Breakpoint 1 at metadata.lo:9 (Child)
Hit breakpoint 1: metadata.lo:9
Hardware watchpoint 2: this.count
Hardware watchpoint 3: this.enabled
Hit watchpoint 2: this.count at metadata.lo:4
Old value = 0
New value = 7
Hit watchpoint 3: this.enabled at metadata.lo:9
Old value = false
New value = true
Hardware watchpoint 4: this.label
Hit watchpoint 4: this.label at metadata.lo:9
Old value = \"\"
New value = \"debug\"
Breakpoint 5 at metadata.lo:30 (main)
Hit breakpoint 5: metadata.lo:30
Hardware watchpoint 6: ready
Hit watchpoint 6: ready at metadata.lo:30
Old value = false
New value = true
Debuggee exited with code 7
";
    assert_eq!(batch("watch", script), golden);
}

#[test]
fn the_interactive_prompt_reports_errors_and_goes_on() {
    let program = fixture_copy("repl");
    let launcher = LiveLauncher(LaunchOptions {
        program: program.clone(),
        args: vec![],
        output: None,
        stdin: None,
    });
    let mut engine = lo_debugger::load_engine(launcher, &program).unwrap();
    let mut input =
        std::io::Cursor::new("break metadata.lo:30\nrun\n\nprint nope\nprint ready\ncontinue\n");
    let mut out = Vec::new();
    lo_debugger::repl::run(&mut engine, &mut input, &mut out).unwrap();
    let _ = std::fs::remove_file(program);
    let p = lo_debugger::repl::PROMPT;
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!(
            "{p}Breakpoint 1 at metadata.lo:30 (main)\n\
             {p}Hit breakpoint 1: metadata.lo:30\n\
             {p}{p}eval: No symbol \"nope\" in current context.\n\
             {p}ready = false\n\
             {p}Debuggee exited with code 7\n\
             {p}\n"
        )
    );
}
