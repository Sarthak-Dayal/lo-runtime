//! The published golden for the handout's `test_18` example, built from events.
//! The output must match byte for byte.

use lo_debugger::transcript::{render_all, Event, FrameLine};

const GOLDEN: &str = "\
Breakpoint 1 at test_18.lo:19 (main)
Hit breakpoint 1: test_18.lo:19
#0  main () at test_18.lo:19
c = null
Stopped: test_18.lo:20
c = circle@<heap> (radius = 4)
Debuggee exited with code 48
";

#[test]
fn spec_example_matches_golden() {
    let file = || "test_18.lo".to_string();
    let events = vec![
        Event::BreakpointSet {
            number: 1,
            file: file(),
            line: 19,
            function: "main".into(),
        },
        Event::BreakpointHit {
            number: 1,
            file: file(),
            line: 19,
        },
        Event::Backtrace(vec![FrameLine {
            level: 0,
            function: "main".into(),
            args: vec![],
            file: file(),
            line: 19,
        }]),
        Event::Value {
            expr: "c".into(),
            value: "null".into(),
        },
        Event::Stopped {
            file: file(),
            line: 20,
        },
        Event::Value {
            expr: "c".into(),
            value: "circle@<heap> (radius = 4)".into(),
        },
        Event::Exited { code: 48 },
    ];
    assert_eq!(render_all(&events), GOLDEN);
}

#[test]
fn authored_triples_use_the_supported_script_grammar() {
    use lo_debugger::script::parse_script;

    let scripts = [
        ("abort", include_str!("../../tests/debugger/abort.gdb")),
        ("calls", include_str!("../../tests/debugger/calls.gdb")),
        (
            "field-watch",
            include_str!("../../tests/debugger/field-watch.gdb"),
        ),
        (
            "local-watch",
            include_str!("../../tests/debugger/local-watch.gdb"),
        ),
        ("memory", include_str!("../../tests/debugger/memory.gdb")),
        ("objects", include_str!("../../tests/debugger/objects.gdb")),
        (
            "recursion",
            include_str!("../../tests/debugger/recursion.gdb"),
        ),
        ("scalar", include_str!("../../tests/debugger/scalar.gdb")),
    ];
    for (name, script) in scripts {
        let commands = parse_script(script).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(!commands.is_empty(), "{name}");
    }
}
