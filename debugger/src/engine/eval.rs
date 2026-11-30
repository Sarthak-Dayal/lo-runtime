//! Expression evaluation: `print`, `info locals`, `x/1dw`, `set var`.
//! **Owner: Rahik (P4.10b).** Brand ch. 21; D10 for widths.
//!
//! Everything evaluates in the innermost frame (frame 0). Its CFA comes from
//! the CFI row at the pc, so it is right anywhere in the function, including
//! mid-prologue after a `stepi`; a variable's address is
//! `Location::address(cfa)`.
//!
//! An [`Expr`] evaluates to a [`Place`]:
//! - a name: the current subprogram's parameters, then its locals, then the
//!   CU globals (`in`/`out`/`err`);
//! - `a.b`: `a` must be a non-null reference; `b` is looked up in `a`'s
//!   **static** class and its ancestors, as gdb does (printing the object
//!   still shows its dynamic class, via [`crate::value`]);
//! - `$reg`: a register of frame 0;
//! - C address forms: `(T*)e` makes a typed pointer, `p + k` / `p - k`
//!   scale by the pointee size, `*p` is the lvalue at `p`.

use super::{running, Engine};
use crate::error::{Error, Result};
use crate::model::{Addr, Location, Subprogram, Type, TypeId, Variable};
use crate::process::{Launcher, Memory, Process, Regs};
use crate::script::{CBase, CType, Expr, SourceExpr};
use crate::transcript::Event;
use crate::value::{self, RenderMode};

/// Where an expression's value lives, or the value itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// An LO-typed lvalue in memory (variable home, field slot).
    Typed { addr: Addr, ty: TypeId },
    /// A C-typed lvalue from an address form: `*(int*)p` is
    /// `Raw { addr: p, ty: int }`. `ty.pointer_depth == 0` is a scalar.
    Raw { addr: Addr, ty: CType },
    /// A register of frame 0, by script name (`rax`).
    Register(String),
    /// An integer rvalue (literals, `true`/`false`/`null` as 1/0/0).
    Value(i64),
    /// A C pointer rvalue such as `(char*)c`; `ty.pointer_depth >= 1`.
    Pointer { value: Addr, ty: CType },
}

/// Frame 0, captured once per command.
pub(super) struct Frame0 {
    pub regs: Regs,
    pub cfa: Addr,
    pub sub: Subprogram,
}

/// Size in bytes of a value of C type `ty`.
fn c_size(ty: CType) -> u64 {
    if ty.pointer_depth > 0 {
        return 8;
    }
    match ty.base {
        CBase::Char => 1,
        CBase::Int => 4,
        CBase::Long => 8,
    }
}

fn pointee(ty: CType) -> CType {
    CType {
        base: ty.base,
        pointer_depth: ty.pointer_depth - 1,
    }
}

impl<L: Launcher> Engine<L> {
    /// Registers, CFA and subprogram of the innermost frame.
    pub(super) fn frame0(&mut self) -> Result<Frame0> {
        let regs = running(&mut self.proc)?.regs()?;
        let pc = regs.rip;
        let sub = self
            .debug
            .program
            .subprogram_containing(pc)
            .ok_or_else(|| Error::Eval(format!("no LO function contains pc {pc:#x}")))?
            .clone();
        let cfa = self
            .cfa_at(pc, &regs)?
            .ok_or_else(|| Error::Eval(format!("no call-frame information for pc {pc:#x}")))?;
        Ok(Frame0 { regs, cfa, sub })
    }

    fn lookup<'a>(&'a self, frame: &'a Frame0, name: &str) -> Option<&'a Variable> {
        frame
            .sub
            .params
            .iter()
            .chain(&frame.sub.locals)
            .chain(&self.debug.program.globals)
            .find(|v| v.name == name)
    }

    pub(super) fn evaluate(&mut self, expr: &Expr) -> Result<Place> {
        let frame = self.frame0()?;
        self.eval_in(&frame, expr)
    }

    fn eval_in(&mut self, frame: &Frame0, expr: &Expr) -> Result<Place> {
        Ok(match expr {
            Expr::Name(name) => {
                let var = self.lookup(frame, name).ok_or_else(|| {
                    Error::Eval(format!("No symbol \"{name}\" in current context."))
                })?;
                let addr = match var.location {
                    Location::FrameOffset(_) => var.location.address(frame.cfa),
                    Location::Static(a) => a,
                };
                Place::Typed {
                    addr,
                    ty: var.type_id,
                }
            }
            Expr::Field { base, field } => {
                let base = self.eval_in(frame, base)?;
                self.field_of(&base, field)?
            }
            Expr::Register(name) => {
                if frame.regs.by_name(name).is_none() {
                    return Err(Error::Eval(format!("Invalid register `{name}'")));
                }
                Place::Register(name.clone())
            }
            Expr::Int(n) => Place::Value(*n),
            Expr::Bool(b) => Place::Value(i64::from(*b)),
            Expr::Null => Place::Value(0),
            Expr::Cast { ty, expr } => {
                let inner = self.eval_in(frame, expr)?;
                let v = self.scalar(frame, &inner)?;
                if ty.pointer_depth > 0 {
                    Place::Pointer {
                        value: v as Addr,
                        ty: *ty,
                    }
                } else {
                    Place::Value(truncate(v, c_size(*ty)))
                }
            }
            Expr::Deref(inner) => match self.eval_in(frame, inner)? {
                Place::Pointer { value, ty } => Place::Raw {
                    addr: value,
                    ty: pointee(ty),
                },
                Place::Raw { addr, ty } if ty.pointer_depth > 0 => {
                    let mem = running(&mut self.proc)?;
                    Place::Raw {
                        addr: mem.read_u64(addr)?,
                        ty: pointee(ty),
                    }
                }
                _ => {
                    return Err(Error::Eval(
                        "Attempt to take contents of a non-pointer value.".into(),
                    ))
                }
            },
            Expr::Add(a, b) | Expr::Sub(a, b) => {
                let negate = matches!(expr, Expr::Sub(..));
                let (a, b) = (self.eval_in(frame, a)?, self.eval_in(frame, b)?);
                match (&a, &b) {
                    (Place::Pointer { value, ty }, _) => {
                        let k = self.scalar(frame, &b)?;
                        pointer_offset(*value, *ty, k, negate)
                    }
                    (_, Place::Pointer { value, ty }) if !negate => {
                        let k = self.scalar(frame, &a)?;
                        pointer_offset(*value, *ty, k, false)
                    }
                    _ => {
                        let (x, y) = (self.scalar(frame, &a)?, self.scalar(frame, &b)?);
                        Place::Value(if negate {
                            x.wrapping_sub(y)
                        } else {
                            x.wrapping_add(y)
                        })
                    }
                }
            }
        })
    }

    /// `base.field`, with `base` a reference-typed lvalue.
    fn field_of(&mut self, base: &Place, field: &str) -> Result<Place> {
        let Place::Typed { addr, ty } = *base else {
            return Err(Error::Eval(format!(
                "Attempt to extract a component of a value that is not an object (\"{field}\")."
            )));
        };
        let program = &self.debug.program;
        let Some(Type::Pointer { pointee }) = program.types.get(ty) else {
            return Err(Error::Eval(format!(
                "Attempt to extract a component of a value that is not an object (\"{field}\")."
            )));
        };
        let mut class_id = Some(*pointee);
        let member = loop {
            let Some(Type::Class(class)) = class_id.and_then(|id| program.types.get(id)) else {
                return Err(Error::Eval(format!("There is no member named {field}.")));
            };
            if let Some(m) = class.members.iter().find(|m| m.name == field) {
                break m.clone();
            }
            class_id = class.parent;
        };
        let obj = running(&mut self.proc)?.read_u64(addr)?;
        if obj == 0 {
            return Err(Error::Eval(
                "Cannot access memory at address 0x0".to_string(),
            ));
        }
        Ok(Place::Typed {
            addr: obj + member.offset,
            ty: member.type_id,
        })
    }

    /// The integer value of a place, for casts and arithmetic.
    fn scalar(&mut self, frame: &Frame0, place: &Place) -> Result<i64> {
        let mem = running(&mut self.proc)?;
        Ok(match place {
            Place::Typed { addr, ty } => match self.debug.program.types.get(*ty) {
                Some(Type::Int) => i64::from(mem.read_i32(*addr)?),
                Some(Type::Bool) => i64::from(mem.read_u8(*addr)?),
                Some(Type::Pointer { .. }) => mem.read_u64(*addr)? as i64,
                _ => return Err(Error::Eval("value has no integer form".into())),
            },
            Place::Raw { addr, ty } => read_c(mem, *addr, *ty)?,
            Place::Register(name) => frame.regs.by_name(name).unwrap_or(0) as i64,
            Place::Value(v) => *v,
            Place::Pointer { value, .. } => *value as i64,
        })
    }

    /// The transcript's V for a place.
    fn render(&mut self, frame: &Frame0, place: &Place, mode: RenderMode) -> Result<String> {
        match place {
            Place::Typed { addr, ty } => {
                let mem = running(&mut self.proc)?;
                value::render_at(mem, &self.debug.program, *ty, *addr, mode)
            }
            Place::Register(name) => Ok(value::render_register(
                frame.regs.by_name(name).unwrap_or(0),
            )),
            Place::Raw { ty, .. } if ty.pointer_depth > 0 => {
                Ok(format!("{:#x}", self.scalar(frame, place)?))
            }
            Place::Pointer { value, .. } => Ok(format!("{value:#x}")),
            Place::Raw { .. } | Place::Value(_) => Ok(self.scalar(frame, place)?.to_string()),
        }
    }

    pub(super) fn print(&mut self, expr: &SourceExpr) -> Result<Vec<Event>> {
        let frame = self.frame0()?;
        let place = self.eval_in(&frame, &expr.expr)?;
        let value = self.render(&frame, &place, render_mode(&expr.expr))?;
        Ok(vec![Event::Value {
            expr: expr.text.clone(),
            value,
        }])
    }

    /// `x/1dw E`: one signed decimal 4-byte word at the address E's *value*
    /// names, as gdb's `x` does: `x/1dw ((char*)c + 16)` reads the field at
    /// offset 16 of `c`'s object. Printed as `E = V`.
    pub(super) fn examine(&mut self, expr: &SourceExpr) -> Result<Vec<Event>> {
        let frame = self.frame0()?;
        let place = self.eval_in(&frame, &expr.expr)?;
        let addr = self.scalar(&frame, &place)? as Addr;
        let word = running(&mut self.proc)?.read_i32(addr)?;
        Ok(vec![Event::Value {
            expr: expr.text.clone(),
            value: word.to_string(),
        }])
    }

    /// `set var L = V`: write V into L at L's width (int 4, bool 1,
    /// reference 8, from the DWARF types, D10; C lvalues by their C type), or
    /// into a register. Prints nothing.
    pub(super) fn set_var(
        &mut self,
        lvalue: &SourceExpr,
        value: &SourceExpr,
    ) -> Result<Vec<Event>> {
        let frame = self.frame0()?;
        let target = self.eval_in(&frame, &lvalue.expr)?;
        let rhs = self.eval_in(&frame, &value.expr)?;
        let v = self.scalar(&frame, &rhs)?;
        let (addr, width) = match target {
            Place::Typed { addr, ty } => {
                let ty = self
                    .debug
                    .program
                    .types
                    .get(ty)
                    .ok_or_else(|| Error::Eval(format!("unknown type {ty}")))?;
                (addr, ty.value_size())
            }
            Place::Raw { addr, ty } => (addr, c_size(ty)),
            Place::Register(name) => {
                let mut regs = frame.regs;
                regs.set_by_name(&name, v as u64)
                    .ok_or_else(|| Error::Eval(format!("Invalid register `{name}'")))?;
                running(&mut self.proc)?.set_regs(&regs)?;
                return Ok(vec![]);
            }
            Place::Value(_) | Place::Pointer { .. } => {
                return Err(Error::Eval(
                    "Left operand of assignment is not an lvalue.".into(),
                ))
            }
        };
        let bytes = v.to_le_bytes();
        running(&mut self.proc)?.write(addr, &bytes[..width as usize])?;
        Ok(vec![])
    }

    /// `info locals`: the current subprogram's locals (not its parameters,
    /// as gdb), in declaration order.
    pub(super) fn info_locals(&mut self) -> Result<Vec<Event>> {
        let frame = self.frame0()?;
        let mut locals = Vec::with_capacity(frame.sub.locals.len());
        for var in &frame.sub.locals {
            let place = Place::Typed {
                addr: var.location.address(frame.cfa),
                ty: var.type_id,
            };
            locals.push((
                var.name.clone(),
                self.render(&frame, &place, RenderMode::Full)?,
            ));
        }
        Ok(vec![Event::Locals(locals)])
    }
}

fn pointer_offset(value: Addr, ty: CType, k: i64, negate: bool) -> Place {
    let step = (k as u64).wrapping_mul(c_size(pointee(ty)));
    let value = if negate {
        value.wrapping_sub(step)
    } else {
        value.wrapping_add(step)
    };
    Place::Pointer { value, ty }
}

/// Sign-extend the low `size` bytes of `v`.
fn truncate(v: i64, size: u64) -> i64 {
    match size {
        1 => i64::from(v as i8),
        4 => i64::from(v as i32),
        _ => v,
    }
}

fn read_c(mem: &mut dyn Memory, addr: Addr, ty: CType) -> Result<i64> {
    Ok(match c_size(ty) {
        1 => i64::from(mem.read_u8(addr)? as i8),
        4 => i64::from(mem.read_i32(addr)?),
        _ => mem.read_u64(addr)? as i64,
    })
}

/// How `print` / `watch` render an expression's value: a field access
/// shows a reference without its fields (spec: "a reference held in a
/// field"), anything else in full.
pub(super) fn render_mode(expr: &Expr) -> RenderMode {
    match expr {
        Expr::Field { .. } => RenderMode::Field,
        _ => RenderMode::Full,
    }
}
