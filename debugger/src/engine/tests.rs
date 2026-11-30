//! Engine tests over the checked-in `metadata` fixture (real `-g` DWARF and
//! line table) and a scripted [`MockProcess`]. Addresses come from
//! `tests/fixtures/metadata.line.txt`.

use super::Engine;
use crate::dwarf;
use crate::elf::ElfFile;
use crate::model::Addr;
use crate::process::mock::{MockLauncher, MockProcess, MockStop, Resume};
use crate::process::{Memory, Process, Regs, StopReason};
use crate::script::{BreakSpec, Command};
use crate::transcript::Event;

const ELF: &[u8] = include_bytes!("../../tests/fixtures/metadata.elf");

/// The fixture's LO code lies in [0x406000, 0x407000).
const CODE: Addr = 0x406000;

fn engine(mock: MockProcess) -> Engine<MockLauncher> {
    let elf = ElfFile::parse(ELF.to_vec()).unwrap();
    let debug = dwarf::load(&elf).unwrap();
    Engine::new(MockLauncher(mock), debug, elf.symbols().unwrap())
}

fn idle() -> Engine<MockLauncher> {
    engine(MockProcess::new())
}

fn set(e: &mut Engine<MockLauncher>, spec: BreakSpec) -> Result<Event, String> {
    e.execute(&Command::Break(spec))
        .map(|mut v| v.remove(0))
        .map_err(|err| err.to_string())
}

fn func(name: &str) -> BreakSpec {
    BreakSpec::Function(name.into())
}

fn line(line: u32) -> BreakSpec {
    BreakSpec::FileLine {
        file: "metadata.lo".into(),
        line,
    }
}

fn set_at(number: u32, line: u32, function: &str) -> Event {
    Event::BreakpointSet {
        number,
        file: "metadata.lo".into(),
        line,
        function: function.into(),
    }
}

fn planted_addr(e: &Engine<MockLauncher>, number: u32) -> Addr {
    match &e.points.points[&number] {
        super::breakpoints::Point::Breakpoint { addrs } => addrs[0],
        other => panic!("{other:?}"),
    }
}

#[test]
fn line_breakpoints_use_statement_rows_and_slide_past_lines_without_code() {
    let mut e = idle();
    assert_eq!(set(&mut e, line(30)), Ok(set_at(1, 30, "main")));
    assert_eq!(planted_addr(&e, 1), 0x4066db);
    // Line 12 only declares locals: slides to line 13's statement row.
    assert_eq!(set(&mut e, line(12)), Ok(set_at(2, 13, "same")));
    assert_eq!(planted_addr(&e, 2), 0x4062ee);
    // A path prefix in the script still matches the file's base name.
    let with_dir = BreakSpec::FileLine {
        file: "src/metadata.lo".into(),
        line: 9,
    };
    assert_eq!(set(&mut e, with_dir), Ok(set_at(3, 9, "Child")));
    assert_eq!(planted_addr(&e, 3), 0x4061b0);
}

#[test]
fn function_breakpoints_stop_at_prologue_end() {
    let mut e = idle();
    // `main` is Main.main; the external C wrapper is never chosen.
    assert_eq!(set(&mut e, func("main")), Ok(set_at(1, 27, "main")));
    assert_eq!(planted_addr(&e, 1), 0x40643a);
    assert_eq!(set(&mut e, func("Child.same")), Ok(set_at(2, 13, "same")));
    assert_eq!(planted_addr(&e, 2), 0x4062ec);
    assert_eq!(set(&mut e, func("same")), Ok(set_at(3, 13, "same")));
    assert_eq!(set(&mut e, func("Child.Child")), Ok(set_at(4, 9, "Child")));
    assert_eq!(planted_addr(&e, 4), 0x4061ae);
    assert_eq!(set(&mut e, func("Main.main")), Ok(set_at(5, 27, "main")));
}

#[test]
fn address_breakpoints_report_the_containing_line() {
    let mut e = idle();
    let spec = BreakSpec::Address(0x40653a);
    assert_eq!(set(&mut e, spec), Ok(set_at(1, 28, "main")));
}

#[test]
fn unknown_targets_are_errors_and_use_no_number() {
    let mut e = idle();
    assert!(set(&mut e, func("Base.same"))
        .unwrap_err()
        .contains("not defined"));
    assert!(set(&mut e, func("nothing"))
        .unwrap_err()
        .contains("not defined"));
    assert!(set(&mut e, line(99)).unwrap_err().contains("No line 99"));
    assert_eq!(set(&mut e, line(30)), Ok(set_at(1, 30, "main")));
}

#[test]
fn delete_needs_an_existing_number() {
    let mut e = idle();
    set(&mut e, line(30)).unwrap();
    assert!(e.execute(&Command::Delete(2)).is_err());
    assert_eq!(e.execute(&Command::Delete(1)).unwrap(), vec![]);
    assert!(e.execute(&Command::Delete(1)).is_err());
}

#[test]
fn continue_before_run_is_an_error() {
    let mut e = idle();
    assert!(e.execute(&Command::Continue).is_err());
}

fn stop(reason: StopReason, rip: Addr) -> MockStop {
    MockStop {
        reason,
        regs: Regs {
            rip,
            ..Regs::default()
        },
    }
}

fn code_mock(stops: Vec<MockStop>) -> MockProcess {
    let mut mock = MockProcess::new();
    mock.map(CODE, (0..0x1000).map(|i| i as u8).collect());
    mock.stops.extend(stops);
    mock
}

fn original_byte(addr: Addr) -> u8 {
    (addr - CODE) as u8
}

fn mock_of(e: &mut Engine<MockLauncher>) -> &mut MockProcess {
    e.proc.as_mut().expect("running")
}

#[test]
fn run_plants_hits_and_continue_steps_over_then_replants() {
    let (bp1, bp2) = (0x4066db, 0x406791); // lines 30 and 32
    let mut e = engine(code_mock(vec![
        stop(StopReason::SoftwareBreak, bp1 + 1),
        stop(StopReason::SingleStep, 0x4066e2),
        stop(StopReason::SoftwareBreak, bp2 + 1),
        stop(StopReason::Exited(7), 0),
    ]));
    set(&mut e, line(30)).unwrap();
    set(&mut e, line(32)).unwrap();

    let hit = |n, line| Event::BreakpointHit {
        number: n,
        file: "metadata.lo".into(),
        line,
    };
    assert_eq!(e.execute(&Command::Run).unwrap(), vec![hit(1, 30)]);
    let m = mock_of(&mut e);
    assert_eq!(m.regs.rip, bp1, "pc rewound onto the breakpoint");
    assert_eq!(m.read_u8(bp1).unwrap(), 0xcc);
    assert_eq!(m.read_u8(bp2).unwrap(), 0xcc);

    assert_eq!(e.execute(&Command::Continue).unwrap(), vec![hit(2, 32)]);
    let m = mock_of(&mut e);
    assert_eq!(m.read_u8(bp1).unwrap(), 0xcc, "replanted after the step");
    assert_eq!(m.resumes, vec![Resume::Cont, Resume::Step, Resume::Cont]);

    assert_eq!(
        e.execute(&Command::Continue).unwrap(),
        vec![Event::Exited { code: 7 }]
    );
    assert!(e.proc.is_none());
    assert!(e.execute(&Command::Continue).is_err());
}

#[test]
fn delete_unplants_and_breakpoints_set_while_running_are_planted() {
    let bp = 0x4066db;
    let late = 0x406839; // line 33
    let mut e = engine(code_mock(vec![
        stop(StopReason::SoftwareBreak, bp + 1),
        stop(StopReason::SoftwareBreak, late + 1),
    ]));
    set(&mut e, line(30)).unwrap();
    e.execute(&Command::Run).unwrap();

    e.execute(&Command::Delete(1)).unwrap();
    assert_eq!(mock_of(&mut e).read_u8(bp).unwrap(), original_byte(bp));

    assert_eq!(set(&mut e, line(33)), Ok(set_at(2, 33, "main")));
    assert_eq!(mock_of(&mut e).read_u8(late).unwrap(), 0xcc);

    // Breakpoint 1 is gone, so continue does not step over the old address.
    let events = e.execute(&Command::Continue).unwrap();
    assert_eq!(
        events,
        vec![Event::BreakpointHit {
            number: 2,
            file: "metadata.lo".into(),
            line: 33
        }]
    );
    assert_eq!(mock_of(&mut e).resumes, vec![Resume::Cont, Resume::Cont]);
}

#[test]
fn two_breakpoints_on_one_address_share_one_saved_byte() {
    let bp = 0x4066db;
    let mut e = engine(code_mock(vec![stop(StopReason::SoftwareBreak, bp + 1)]));
    set(&mut e, line(30)).unwrap();
    set(&mut e, BreakSpec::Address(bp)).unwrap();
    e.execute(&Command::Run).unwrap();
    e.execute(&Command::Delete(1)).unwrap();
    assert_eq!(
        mock_of(&mut e).read_u8(bp).unwrap(),
        0xcc,
        "2 still wants it"
    );
    e.execute(&Command::Delete(2)).unwrap();
    assert_eq!(mock_of(&mut e).read_u8(bp).unwrap(), original_byte(bp));
}

#[test]
fn an_int3_the_debugger_did_not_plant_is_an_error() {
    let mut e = engine(code_mock(vec![stop(StopReason::SoftwareBreak, 0x406500)]));
    assert!(e.execute(&Command::Run).is_err());
}

// ---------------------------------------------------------------------------
// print / info locals over a mock frame stopped at line 30 of Main.main
// ---------------------------------------------------------------------------

const RBP: Addr = 0x7fff_0000_1000;

/// Stopped at line 30 (inside `main`, after its prologue: CFA = rbp + 16)
/// with every local zeroed: references null, `ready` false.
fn stopped_in_main() -> Engine<MockLauncher> {
    let mut mock = code_mock(vec![stop(StopReason::SoftwareBreak, 0x4066db + 1)]);
    mock.map(RBP - 0x400, vec![0; 0x800]);
    mock.stops[0].regs.rbp = RBP;
    mock.stops[0].regs.rax = (-5i64) as u64;
    let mut e = engine(mock);
    set(&mut e, line(30)).unwrap();
    e.execute(&Command::Run).unwrap();
    e
}

fn print(e: &mut Engine<MockLauncher>, text: &str) -> Result<String, String> {
    let expr = crate::script::parse_expr(text).unwrap();
    let source = crate::script::SourceExpr {
        text: text.into(),
        expr,
    };
    match e.execute(&Command::Print(source)) {
        Ok(mut events) => match events.remove(0) {
            Event::Value { expr, value } => {
                assert_eq!(expr, text, "EXPR is echoed as written");
                Ok(value)
            }
            other => panic!("{other:?}"),
        },
        Err(err) => Err(err.to_string()),
    }
}

/// Home-slot address of `main`'s local `name`, from the fixture's DWARF.
fn home_of(e: &Engine<MockLauncher>, name: &str) -> Addr {
    let main = e.debug.program.subprograms_named("main").next().unwrap();
    let var = main.locals.iter().find(|v| v.name == name).unwrap();
    var.location.address(RBP + 16)
}

#[test]
fn info_locals_lists_locals_in_declaration_order() {
    let mut e = stopped_in_main();
    let events = e.execute(&Command::InfoLocals).unwrap();
    let names = |events: &[Event]| match &events[0] {
        Event::Locals(l) => l
            .iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        names(&events),
        [
            "child=null",
            "base=null",
            "leaf=null",
            "ready=false",
            "text=null"
        ]
    );
}

#[test]
fn print_reads_home_slots_registers_and_literals() {
    let mut e = stopped_in_main();
    let ready = home_of(&e, "ready");
    mock_of(&mut e).write(ready, &[1]).unwrap();
    assert_eq!(print(&mut e, "ready").as_deref(), Ok("true"));
    assert_eq!(print(&mut e, "child").as_deref(), Ok("null"));
    assert_eq!(print(&mut e, "$rax").as_deref(), Ok("-5"));
    assert_eq!(print(&mut e, "42").as_deref(), Ok("42"));
}

#[test]
fn address_forms_scale_by_the_pointee_size() {
    let mut e = stopped_in_main();
    let slot = home_of(&e, "child");
    // A fake object whose 16-byte field holds 35, and child pointing at it.
    let obj = RBP - 0x200;
    mock_of(&mut e)
        .write(obj + 16, &35i32.to_le_bytes())
        .unwrap();
    mock_of(&mut e).write(slot, &obj.to_le_bytes()).unwrap();
    assert_eq!(
        print(&mut e, "*(int*)((char*)child + 16)").as_deref(),
        Ok("35")
    );
    assert_eq!(print(&mut e, "*((int*)child + 4)").as_deref(), Ok("35"));
}

#[test]
fn bad_names_fields_and_null_receivers_are_errors() {
    let mut e = stopped_in_main();
    assert!(print(&mut e, "nope")
        .unwrap_err()
        .contains("No symbol \"nope\""));
    assert!(print(&mut e, "$nope")
        .unwrap_err()
        .contains("Invalid register"));
    // child is a null Child: its fields cannot be read.
    assert!(print(&mut e, "child.label")
        .unwrap_err()
        .contains("address 0x0"));
    // base is declared Base: `next` is only on Child (static type, as gdb).
    assert!(print(&mut e, "base.next")
        .unwrap_err()
        .contains("no member named next"));
    assert!(print(&mut e, "ready.x")
        .unwrap_err()
        .contains("not an object"));
}

#[test]
fn print_before_run_is_an_error() {
    let mut e = idle();
    assert!(print(&mut e, "ready").is_err());
}

// ---------------------------------------------------------------------------
// x/1dw and set var
// ---------------------------------------------------------------------------

fn source(text: &str) -> crate::script::SourceExpr {
    crate::script::SourceExpr {
        text: text.into(),
        expr: crate::script::parse_expr(text).unwrap(),
    }
}

fn set_var(e: &mut Engine<MockLauncher>, lvalue: &str, value: &str) -> Result<(), String> {
    let command = Command::SetVar {
        lvalue: source(lvalue),
        value: source(value),
    };
    match e.execute(&command) {
        Ok(events) => {
            assert!(events.is_empty(), "set var prints nothing");
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    }
}

fn examine(e: &mut Engine<MockLauncher>, text: &str) -> String {
    match e
        .execute(&Command::Examine(source(text)))
        .unwrap()
        .remove(0)
    {
        Event::Value { expr, value } => {
            assert_eq!(expr, text);
            value
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn set_var_writes_the_declared_width_only() {
    let mut e = stopped_in_main();
    let ready = home_of(&e, "ready");
    // Fill the 8-byte slot so a too-wide write would show.
    mock_of(&mut e).write(ready, &[0xaa; 8]).unwrap();
    set_var(&mut e, "ready", "1").unwrap();
    let mut slot = [0; 8];
    mock_of(&mut e).read(ready, &mut slot).unwrap();
    assert_eq!(
        slot,
        [1, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa],
        "bool is 1 byte"
    );
    assert_eq!(print(&mut e, "ready").as_deref(), Ok("true"));

    set_var(&mut e, "ready", "false").unwrap();
    assert_eq!(print(&mut e, "ready").as_deref(), Ok("false"));
}

#[test]
fn set_var_on_fields_c_lvalues_and_registers() {
    let mut e = stopped_in_main();
    let obj = RBP - 0x200;
    let slot = home_of(&e, "leaf");
    mock_of(&mut e).write(slot, &obj.to_le_bytes()).unwrap();
    mock_of(&mut e).write(obj + 16, &[0xaa; 8]).unwrap();

    // leaf.value is an int field at offset 16: 4 bytes, sign included.
    set_var(&mut e, "leaf.value", "-2").unwrap();
    assert_eq!(examine(&mut e, "((char*)leaf + 16)"), "-2");
    let mut field = [0; 8];
    mock_of(&mut e).read(obj + 16, &mut field).unwrap();
    assert_eq!(field[4..], [0xaa; 4], "int is 4 bytes");

    set_var(&mut e, "*(int*)((char*)leaf + 16)", "77").unwrap();
    assert_eq!(print(&mut e, "leaf.value").as_deref(), Ok("77"));

    // The right-hand side may be another variable.
    set_var(&mut e, "leaf.value", "leaf.value - 7").unwrap();
    assert_eq!(print(&mut e, "leaf.value").as_deref(), Ok("70"));

    set_var(&mut e, "$rax", "42").unwrap();
    assert_eq!(mock_of(&mut e).regs.rax, 42);
    assert_eq!(print(&mut e, "$rax").as_deref(), Ok("42"));
}

#[test]
fn set_var_rejects_rvalues_and_bad_registers() {
    let mut e = stopped_in_main();
    assert!(set_var(&mut e, "(char*)child + 1", "3")
        .unwrap_err()
        .contains("not an lvalue"));
    assert!(set_var(&mut e, "$nope", "3")
        .unwrap_err()
        .contains("Invalid register"));
}

// ---------------------------------------------------------------------------
// backtrace over a hand-built recursive stack
// ---------------------------------------------------------------------------

/// `same` calling itself once, called from `main`. In an LO body the CFI
/// says CFA = rbp + 16, saved rbp at CFA - 16, return address at CFA - 8.
#[test]
fn backtrace_unwinds_recursion_through_cfi() {
    let (r0, r1, r2) = (RBP - 0x300, RBP - 0x200, RBP - 0x100);
    let mut mock = code_mock(vec![stop(StopReason::SoftwareBreak, 0x4062ee + 1)]);
    mock.map(RBP - 0x400, vec![0; 0x800]);
    mock.stops[0].regs.rbp = r0;
    let mut e = engine(mock);
    set(&mut e, line(13)).unwrap(); // in `same`, at 0x4062ee
    e.execute(&Command::Run).unwrap();

    let write = |e: &mut Engine<MockLauncher>, at: Addr, v: u64| {
        mock_of(e).write(at, &v.to_le_bytes()).unwrap();
    };
    // frame 0 (same) -> frame 1 (same): returns mid-line 13.
    write(&mut e, r0, r1);
    write(&mut e, r0 + 8, 0x406321);
    // frame 1 (same) -> frame 2 (main): returns into line 28's call.
    write(&mut e, r1, r2);
    write(&mut e, r1 + 8, 0x40653a);
    // frame 2 (main): no caller.
    write(&mut e, r2, 0);
    write(&mut e, r2 + 8, 0);

    // Give each `same` frame its own `a`.
    let same = e.debug.program.subprograms_named("same").next().unwrap();
    let a = same.params.iter().find(|p| p.name == "a").unwrap().location;
    let (a0, a1) = (a.address(r0 + 16), a.address(r1 + 16));
    mock_of(&mut e).write(a0, &10i32.to_le_bytes()).unwrap();
    mock_of(&mut e).write(a1, &11i32.to_le_bytes()).unwrap();

    let events = e.execute(&Command::Backtrace).unwrap();
    let text = crate::transcript::render_all(&events);
    assert_eq!(
        text,
        "\
#0   same (other=null, flag=false, text=null, a=10, b=0, c=0, d=0) at metadata.lo:13
#1   same (other=null, flag=false, text=null, a=11, b=0, c=0, d=0) at metadata.lo:13
#2   main () at metadata.lo:28
"
    );
}

#[test]
fn backtrace_stops_on_a_stack_that_does_not_grow() {
    let r0 = RBP - 0x300;
    let mut mock = code_mock(vec![stop(StopReason::SoftwareBreak, 0x4062ee + 1)]);
    mock.map(RBP - 0x400, vec![0; 0x800]);
    mock.stops[0].regs.rbp = r0;
    let mut e = engine(mock);
    set(&mut e, line(13)).unwrap();
    e.execute(&Command::Run).unwrap();
    // The saved rbp points back at the same frame: a loop.
    mock_of(&mut e).write(r0, &r0.to_le_bytes()).unwrap();
    mock_of(&mut e)
        .write(r0 + 8, &0x406321u64.to_le_bytes())
        .unwrap();
    let frames = e.frames().unwrap();
    assert_eq!(frames.len(), 1);
}
