//! Engine tests over the checked-in `metadata` fixture (real `-g` DWARF and
//! line table) and a scripted [`MockProcess`]. Addresses come from
//! `tests/fixtures/metadata.line.txt`.

use super::Engine;
use crate::dwarf;
use crate::elf::ElfFile;
use crate::model::Addr;
use crate::process::mock::{MockLauncher, MockProcess, MockStop, Resume};
use crate::process::{Memory, Regs, StopReason};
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
