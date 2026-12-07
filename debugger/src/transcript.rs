//! Transcript printer. **Owner: Sarthak (P4.12b).** Spec p. 3.
//!
//! [`Event`] is **shared contract**: the engine emits events, already
//! carrying rendered values (from [`crate::value`]), and this module turns
//! them into bytes. Output must match golden transcripts byte for byte.
//!
//! Grammar (spec p. 3, verbatim):
//!
//! ```text
//! set-break ::= Breakpoint N at FILE:L (FN)
//! set-watch ::= Hardware watchpoint N: EXPR
//! bp-stop   ::= Hit breakpoint N: FILE:L
//! wp-stop   ::= Hit watchpoint N: EXPR at FILE:L NEWLINE
//!               Old value = V NEWLINE
//!               New value = V
//! step-stop ::= Stopped: FILE:L
//! bt-line   ::= #K   FN (ARGS) at FILE:L
//! value     ::= EXPR = V
//! locals    ::= NAME = V ...   |   No locals.
//! exit      ::= Debuggee exited with code D
//! ```
//!
//! Open point to confirm against the published triples: `info locals`
//! with several locals is assumed one `NAME = V` per line; `bt-line` has
//! three spaces after `#K` in the spec example.
//!
//! Verified by `tests/transcript_spec_example.rs` passes (un-ignore it).

/// One observable result of a command. `run`, `continue`, `delete` and
/// `set var` produce no event of their own; a resume yields only the stop or
/// exit it reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    BreakpointSet {
        number: u32,
        file: String,
        line: u32,
        function: String,
    },
    WatchpointSet {
        number: u32,
        expr: String,
    },
    BreakpointHit {
        number: u32,
        file: String,
        line: u32,
    },
    WatchpointHit {
        number: u32,
        expr: String,
        file: String,
        line: u32,
        old: String,
        new: String,
    },
    /// After `step`, `next`, `stepi`.
    Stopped {
        file: String,
        line: u32,
    },
    Backtrace(Vec<FrameLine>),
    /// `print` / `x/1dw`; `expr` is the script text.
    Value {
        expr: String,
        value: String,
    },
    /// `(name, rendered value)` in DIE order; empty prints `No locals.`.
    Locals(Vec<(String, String)>),
    Snapshot {
        expr: String,
        objects: usize,
        paths: usize,
    },
    Diff {
        expr: String,
        changes: Vec<PathChange>,
    },
    Exited {
        code: i32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathChange {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameLine {
    /// K, counted from 0 over LO frames only.
    pub level: usize,
    pub function: String,
    /// `(name, rendered value)`, `this` already omitted, references as
    /// `<heap>` (see [`crate::value::RenderMode::Arg`]).
    pub args: Vec<(String, String)>,
    pub file: String,
    pub line: u32,
}

/// The transcript text for one event, newline-terminated (possibly several
/// lines).
pub fn render(event: &Event) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    match event {
        Event::BreakpointSet {
            number,
            file,
            line,
            function,
        } => writeln!(
            out,
            "Breakpoint {number} at {}:{line} ({function})",
            basename(file)
        ),
        Event::WatchpointSet { number, expr } => {
            writeln!(out, "Hardware watchpoint {number}: {expr}")
        }
        Event::BreakpointHit { number, file, line } => {
            writeln!(out, "Hit breakpoint {number}: {}:{line}", basename(file))
        }
        Event::WatchpointHit {
            number,
            expr,
            file,
            line,
            old,
            new,
        } => writeln!(
            out,
            "Hit watchpoint {number}: {expr} at {}:{line}\nOld value = {old}\nNew value = {new}",
            basename(file)
        ),
        Event::Stopped { file, line } => writeln!(out, "Stopped: {}:{line}", basename(file)),
        Event::Backtrace(frames) => {
            for frame in frames {
                let args = frame
                    .args
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    out,
                    "#{}  {} ({args}) at {}:{}",
                    frame.level,
                    frame.function,
                    basename(&frame.file),
                    frame.line
                )
                .expect("writing to String cannot fail");
            }
            Ok(())
        }
        Event::Value { expr, value } => writeln!(out, "{expr} = {value}"),
        Event::Snapshot { expr, objects, paths } => {
            writeln!(out, "Snapshot {expr}: {objects} objects, {paths} paths")
        }
        Event::Diff { expr, changes } => {
            writeln!(out, "Diff {expr}: {} changed paths", changes.len())
                .expect("writing to String cannot fail");
            for change in changes {
                let before = change.before.as_deref().unwrap_or("<absent>");
                let after = change.after.as_deref().unwrap_or("<absent>");
                writeln!(out, "{}: {before} → {after}", change.path)
                    .expect("writing to String cannot fail");
            }
            Ok(())
        }
        Event::Locals(locals) if locals.is_empty() => writeln!(out, "No locals."),
        Event::Locals(locals) => {
            for (name, value) in locals {
                writeln!(out, "{name} = {value}").expect("writing to String cannot fail");
            }
            Ok(())
        }
        Event::Exited { code } => writeln!(out, "Debuggee exited with code {code}"),
    }
    .expect("writing to String cannot fail");
    out
}

fn basename(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

/// Concatenate [`render`] over a run's events.
pub fn render_all(events: &[Event]) -> String {
    events.iter().map(render).collect()
}
