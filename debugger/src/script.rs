//! Command-script parser. **Owner: Sarthak (P4.12a).** Spec p. 3.
//!
//! [`Command`] and [`Expr`] are **shared contract** (the engine matches on
//! them); the parsing functions are Sarthak's.
//!
//! Graded scripts use only these forms (one per line; skip blank lines):
//! `run`, `continue`, `break <function>`, `break <file>:<line>`,
//! `break *<address>`, `delete <n>`, `stepi`, `step`, `next`, `backtrace`,
//! `info locals`, `print <expr>`, `x/1dw <expr>`,
//! `set var <lvalue> = <value>`, `watch <expr>`.
//!
//! Optional object graph inspection uses `snapshot <expr>` and `diff`.
//!
//! `<expr>`: a local or parameter name; `a.b` (chains allowed; inside a
//! method a field is `this.radius`, never bare); a register `$rax`;
//! an integer (decimal or `0x` hex, optionally negative); `true`, `false`,
//! `null`; and C-style address forms such as `*(int*)((char*)c + 16)`.
//!
//! Done when: unit tests parse every form above, including the spec's
//! address example, and the spec example script (spec p. 2) round-trips.

use crate::error::{Error, Result};
use crate::model::Addr;

/// One script line, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Continue,
    Break(BreakSpec),
    /// Breakpoints and watchpoints share one numbering from 1.
    Delete(u32),
    StepI,
    Step,
    Next,
    Backtrace,
    InfoLocals,
    Print(SourceExpr),
    /// Capture an object graph using the executable's LO-5 field metadata.
    Snapshot(SourceExpr),
    /// Compare the current graph with the last capture.
    Diff,
    /// `x/1dw <expr>`: one signed decimal 4-byte word at the address.
    Examine(SourceExpr),
    SetVar {
        lvalue: SourceExpr,
        value: SourceExpr,
    },
    Watch(SourceExpr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BreakSpec {
    /// `break Foo` / `break Foo.bar`.
    Function(String),
    FileLine {
        file: String,
        line: u32,
    },
    /// `break *0x401136`.
    Address(Addr),
}

/// An expression plus its text exactly as written in the script: `print`,
/// `x/1dw` and `watch` echo the text in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceExpr {
    pub text: String,
    pub expr: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// A local, parameter, or `this`.
    Name(String),
    Field {
        base: Box<Expr>,
        field: String,
    },
    /// `$rax` → `"rax"`.
    Register(String),
    Int(i64),
    Bool(bool),
    Null,
    /// `(T*)e`.
    Cast {
        ty: CType,
        expr: Box<Expr>,
    },
    /// `*e`, where `e` has a C pointer type.
    Deref(Box<Expr>),
    /// Address of a memory lvalue, as in `x/1dw &count`.
    AddressOf(Box<Expr>),
    /// `e + k` / `e - k` on a pointer (scaled by pointee size) or an int.
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
}

/// The C types that appear in address forms: `int*`, `char*`, `long*`,
/// possibly with more `*`s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CType {
    pub base: CBase,
    /// Number of `*`s (at least 1 in practice).
    pub pointer_depth: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CBase {
    /// 1 byte.
    Char,
    /// 4 bytes.
    Int,
    /// 8 bytes.
    Long,
}

/// Parse a whole script; errors carry the 1-based line number.
pub fn parse_script(text: &str) -> Result<Vec<Command>> {
    let mut commands = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match parse_command(line) {
            Ok(command) => commands.push(command),
            Err(Error::Script { msg, .. }) => {
                return Err(Error::Script {
                    line: index + 1,
                    msg,
                })
            }
            Err(other) => return Err(other),
        }
    }
    Ok(commands)
}

pub fn parse_command(line: &str) -> Result<Command> {
    let line = line.trim();
    let (verb, rest) = split_word(line);
    let command = match (verb, rest) {
        ("run", "") => Command::Run,
        ("continue", "") => Command::Continue,
        ("stepi", "") => Command::StepI,
        ("step", "") => Command::Step,
        ("next", "") => Command::Next,
        ("backtrace", "") => Command::Backtrace,
        ("info", "locals") => Command::InfoLocals,
        ("break", rest) => Command::Break(parse_break(rest)?),
        ("delete", rest) => Command::Delete(positive(rest, "breakpoint or watchpoint number")?),
        ("print", rest) => Command::Print(source_expr(rest)?),
        ("snapshot", rest) => Command::Snapshot(source_expr(rest)?),
        ("diff", "") => Command::Diff,
        ("x/1dw", rest) => Command::Examine(source_expr(rest)?),
        ("watch", rest) => Command::Watch(source_expr(rest)?),
        ("set", rest) => parse_set_var(rest)?,
        _ => {
            return Err(script_error(format!(
                "unknown command or unexpected arguments: {line}"
            )))
        }
    };
    Ok(command)
}

fn parse_set_var(text: &str) -> Result<Command> {
    let ("var", assignment) = split_word(text) else {
        return Err(script_error("expected set var <lvalue> = <value>"));
    };
    let (lvalue, value) = assignment
        .split_once('=')
        .ok_or_else(|| script_error("expected '=' in set var"))?;
    let lvalue = source_expr(lvalue)?;
    if !matches!(
        lvalue.expr,
        Expr::Name(_) | Expr::Field { .. } | Expr::Register(_) | Expr::Deref(_)
    ) {
        return Err(script_error("set var requires a writable location"));
    }
    Ok(Command::SetVar {
        lvalue,
        value: source_expr(value)?,
    })
}

fn split_word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, rest)| (word, rest.trim()))
}

fn parse_break(text: &str) -> Result<BreakSpec> {
    if let Some(address) = text.strip_prefix('*') {
        return magnitude(address.trim())
            .map(BreakSpec::Address)
            .ok_or_else(|| {
                script_error("expected a raw decimal or hexadecimal breakpoint address")
            });
    }
    if let Some((file, line)) = text.rsplit_once(':') {
        if file.is_empty() {
            return Err(script_error("expected a file before ':'"));
        }
        return Ok(BreakSpec::FileLine {
            file: file.into(),
            line: positive(line, "source line")?,
        });
    }
    if !text.is_empty() && text.split('.').all(is_identifier) {
        return Ok(BreakSpec::Function(text.into()));
    }
    Err(script_error("expected a function, file:line, or *address"))
}

fn positive(text: &str, what: &str) -> Result<u32> {
    text.parse::<u32>()
        .ok()
        .filter(|&number| number != 0)
        .ok_or_else(|| script_error(format!("expected a positive {what}")))
}

fn magnitude(text: &str) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        text.parse().ok()
    }
}

fn source_expr(text: &str) -> Result<SourceExpr> {
    let text = text.trim();
    Ok(SourceExpr {
        text: text.into(),
        expr: parse_expr(text)?,
    })
}

fn script_error(msg: impl Into<String>) -> Error {
    Error::Script {
        line: 1,
        msg: msg.into(),
    }
}

pub fn parse_expr(text: &str) -> Result<Expr> {
    let mut parser = ExprParser { rest: text };
    let expr = parser.sum(0)?;
    if !parser.rest.trim().is_empty() {
        return Err(script_error(format!(
            "unexpected expression text: {}",
            parser.rest.trim()
        )));
    }
    Ok(expr)
}

struct ExprParser<'a> {
    rest: &'a str,
}

impl<'a> ExprParser<'a> {
    fn sum(&mut self, depth: usize) -> Result<Expr> {
        let mut lhs = self.unary(depth)?;
        loop {
            lhs = if self.consume('+') {
                Expr::Add(Box::new(lhs), Box::new(self.unary(depth)?))
            } else if self.consume('-') {
                Expr::Sub(Box::new(lhs), Box::new(self.unary(depth)?))
            } else {
                return Ok(lhs);
            };
        }
    }

    fn unary(&mut self, depth: usize) -> Result<Expr> {
        if depth >= 128 {
            return Err(script_error("expression is nested too deeply"));
        }
        if self.consume('*') {
            return Ok(Expr::Deref(Box::new(self.unary(depth + 1)?)));
        }
        if self.consume('&') {
            return Ok(Expr::AddressOf(Box::new(self.unary(depth + 1)?)));
        }
        if let Some(ty) = self.try_cast()? {
            return Ok(Expr::Cast {
                ty,
                expr: Box::new(self.unary(depth + 1)?),
            });
        }

        let mut base = self.primary(depth)?;
        while self.consume('.') {
            let field = self
                .identifier()
                .ok_or_else(|| script_error("expected a field name after '.'"))?;
            base = Expr::Field {
                base: Box::new(base),
                field: field.into(),
            };
        }
        Ok(base)
    }

    fn primary(&mut self, depth: usize) -> Result<Expr> {
        Ok(if self.consume('(') {
            let expr = self.sum(depth + 1)?;
            self.expect(')')?;
            expr
        } else if self.consume('$') {
            let register = self
                .identifier()
                .ok_or_else(|| script_error("expected a register name"))?;
            Expr::Register(register.into())
        } else if let Some(name) = self.identifier() {
            match name {
                "true" => Expr::Bool(true),
                "false" => Expr::Bool(false),
                "null" => Expr::Null,
                other => Expr::Name(other.into()),
            }
        } else {
            Expr::Int(self.integer()?)
        })
    }

    fn try_cast(&mut self) -> Result<Option<CType>> {
        let saved = self.rest;
        if !self.consume('(') {
            return Ok(None);
        }
        let base = match self.identifier() {
            Some("char") => CBase::Char,
            Some("int") => CBase::Int,
            Some("long") => CBase::Long,
            _ => {
                self.rest = saved;
                return Ok(None);
            }
        };
        if !self.consume('*') {
            self.rest = saved;
            return Ok(None);
        }
        let mut pointer_depth = 1_u8;
        while self.consume('*') {
            pointer_depth = pointer_depth
                .checked_add(1)
                .ok_or_else(|| script_error("too many pointer indirections in cast"))?;
        }
        self.expect(')')?;
        Ok(Some(CType {
            base,
            pointer_depth,
        }))
    }

    fn integer(&mut self) -> Result<i64> {
        let negative = self.consume('-');
        if !negative {
            self.consume('+');
        }
        self.rest = self.rest.trim_start();
        let digits = if self.rest.starts_with("0x") || self.rest.starts_with("0X") {
            2 + self
                .rest
                .bytes()
                .skip(2)
                .take_while(u8::is_ascii_hexdigit)
                .count()
        } else {
            self.rest.bytes().take_while(u8::is_ascii_digit).count()
        };
        let text = &self.rest[..digits];
        let value = magnitude(text).ok_or_else(|| script_error("expected an expression"))?;
        self.rest = &self.rest[digits..];
        let value = if negative {
            -i128::from(value)
        } else {
            i128::from(value)
        };
        i64::try_from(value).map_err(|_| script_error("integer outside signed 64-bit range"))
    }

    fn identifier(&mut self) -> Option<&'a str> {
        self.rest = self.rest.trim_start();
        let mut bytes = self.rest.bytes();
        if !bytes.next().is_some_and(identifier_start) {
            return None;
        }
        let length = 1 + bytes.take_while(|&byte| identifier_continue(byte)).count();
        let text = &self.rest[..length];
        self.rest = &self.rest[length..];
        Some(text)
    }

    fn consume(&mut self, ch: char) -> bool {
        if let Some(rest) = self.rest.trim_start().strip_prefix(ch) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, ch: char) -> Result<()> {
        if self.consume(ch) {
            Ok(())
        } else {
            Err(script_error(format!("expected '{ch}'")))
        }
    }
}

fn identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn identifier_continue(byte: u8) -> bool {
    identifier_start(byte) || byte.is_ascii_digit()
}

fn is_identifier(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(identifier_start) && bytes.all(identifier_continue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graded_commands_and_nested_pointer_expression() {
        let script = "run\ncontinue\nbreak Box.size\nbreak test.lo:4\nbreak *0x401000\n\
                      delete 1\nstepi\nstep\nnext\nbacktrace\ninfo locals\nprint $rax\n\
                      x/1dw *(int*)((char*)c + 16)\nset var this.radius = -0x2\nwatch c.radius\n";
        let commands = parse_script(script).unwrap();
        assert_eq!(commands.len(), 15);
        assert_eq!(
            commands[2],
            Command::Break(BreakSpec::Function("Box.size".into()))
        );
        assert_eq!(
            commands[3],
            Command::Break(BreakSpec::FileLine {
                file: "test.lo".into(),
                line: 4
            })
        );
        assert_eq!(commands[4], Command::Break(BreakSpec::Address(0x401000)));
        let Command::Examine(examine) = &commands[12] else {
            panic!("expected x/1dw")
        };
        assert_eq!(examine.text, "*(int*)((char*)c + 16)");
        let Expr::Deref(cast) = &examine.expr else {
            panic!("expected dereference")
        };
        let Expr::Cast { ty, expr } = cast.as_ref() else {
            panic!("expected int pointer cast")
        };
        assert_eq!(
            *ty,
            CType {
                base: CBase::Int,
                pointer_depth: 1
            }
        );
        let Expr::Add(base, offset) = expr.as_ref() else {
            panic!("expected pointer addition")
        };
        assert_eq!(
            base.as_ref(),
            &Expr::Cast {
                ty: CType {
                    base: CBase::Char,
                    pointer_depth: 1
                },
                expr: Box::new(Expr::Name("c".into())),
            }
        );
        assert_eq!(offset.as_ref(), &Expr::Int(16));
        assert!(
            matches!(&commands[13], Command::SetVar { value, .. } if value.expr == Expr::Int(-2))
        );
    }

    #[test]
    fn malformed_commands_report_the_original_line() {
        assert!(matches!(
            parse_script("run\n\n# comment\nprint *(int*)\n"),
            Err(Error::Script { line: 4, .. })
        ));
        for line in [
            "step extra",
            "break",
            "break t.lo:0",
            "delete 0",
            "set var true = 5",
            "print 0x",
            "set var x == 1",
        ] {
            assert!(parse_command(line).is_err(), "{line}");
        }
        assert_eq!(
            parse_expr("-9223372036854775808").unwrap(),
            Expr::Int(i64::MIN)
        );
    }
}
