//! Value renderer: memory + type → the V of the transcript grammar.
//! **Owner: Sarthak (P4.10a).** Spec p. 3; LO ref §9.7, §6.2–§6.2.2.
//!
//! Rules (spec p. 3):
//! - int: signed decimal (4 bytes). bool: `true` / `false` (read 1 byte).
//! - null reference (pointer value 0): `null`.
//! - String (pointee class named `"String"`): contents in double quotes;
//!   length is a u32 at `obj + 16`, UTF-8 bytes from `obj + 20`. Escaping
//!   of `"` and `\` is an open question (instructor question 8).
//! - Object, [`RenderMode::Full`]: `Class@<heap> (f = V, ...)` using the
//!   **dynamic** class: read the descriptor pointer at `obj + 0`, the name
//!   pointer at `desc + 0` and `name_len` (u32) at `desc + 8`, look the name
//!   up with [`Program::class_named`], then print inherited fields first by
//!   walking `parent` root-first. A reference held in a field prints
//!   `Class@<heap>` with no fields (one level only).
//! - [`RenderMode::Arg`] (backtrace ARGS): non-null references print `<heap>`.
//! - Registers: signed decimal of the 64-bit value ([`render_register`]).
//!
//! Done when: unit tests over a [`crate::process::mock::MockProcess`] memory
//! image cover each rule, including a subclass held in a superclass-typed
//! variable and an object with a reference field.

use crate::error::{Error, Result};
use crate::model::{Addr, ClassType, Member, Program, Type, TypeId};
use crate::process::Memory;

// Offsets from the native LO runtime ABI, §2.1–2.2.
const DESCRIPTOR_NAME_LENGTH_OFFSET: u64 = 8;
const STRING_LENGTH_OFFSET: u64 = 16;
const STRING_BYTES_OFFSET: u64 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderMode {
    /// `print`, `info locals`, watch old/new values.
    Full,
    /// Backtrace ARGS.
    Arg,
    /// Shallow reference display for field watches. Direct `print a.f`
    /// uses Full; references within an object's field list stay shallow.
    Field,
}

#[derive(Clone, Copy)]
enum ValueContext {
    Inspection,
    Argument,
    ObjectField,
}

/// Render the value of type `ty` stored at `addr` (a variable's home slot,
/// a field slot, ...).
pub fn render_at(
    mem: &mut dyn Memory,
    program: &Program,
    ty: TypeId,
    addr: Addr,
    mode: RenderMode,
) -> Result<String> {
    let context = match mode {
        RenderMode::Full => ValueContext::Inspection,
        RenderMode::Arg => ValueContext::Argument,
        RenderMode::Field => ValueContext::ObjectField,
    };
    render_value(mem, program, ty, addr, context)
}

pub fn render_register(value: u64) -> String {
    (value as i64).to_string()
}

/// The dynamic class name of the object at `obj` (non-null), read through
/// the class descriptor (§9.7).
pub fn dynamic_class_name(mem: &mut dyn Memory, obj: Addr) -> Result<String> {
    let descriptor = mem.read_u64(obj)?;
    if descriptor == 0 {
        return Err(Error::Eval("object has a null class descriptor".into()));
    }
    let name = mem.read_u64(descriptor)?;
    let length = mem.read_u32(at(descriptor, DESCRIPTOR_NAME_LENGTH_OFFSET)?)?;
    read_text(mem, name, length)
}

fn render_value(
    mem: &mut dyn Memory,
    program: &Program,
    ty: TypeId,
    addr: Addr,
    context: ValueContext,
) -> Result<String> {
    let ty = program
        .types
        .get(ty)
        .ok_or_else(|| Error::Eval(format!("unknown value type {ty}")))?;
    match ty {
        Type::Int => Ok(mem.read_i32(addr)?.to_string()),
        Type::Bool => Ok((mem.read_u8(addr)? != 0).to_string()),
        Type::Pointer { pointee } => {
            let obj = mem.read_u64(addr)?;
            if obj == 0 {
                return Ok("null".into());
            }
            if matches!(context, ValueContext::Argument) {
                return Ok("<heap>".into());
            }
            if class(program, *pointee)?.name == "String" {
                return render_string(mem, obj);
            }
            let name = dynamic_class_name(mem, obj)?;
            if matches!(context, ValueContext::Inspection) {
                render_object(mem, program, obj, &name)
            } else {
                Ok(format!("{name}@<heap>"))
            }
        }
        Type::Class(_) => Err(Error::Eval(
            "class values must be stored as references".into(),
        )),
    }
}

fn class(program: &Program, id: TypeId) -> Result<&ClassType> {
    match program.types.get(id) {
        Some(Type::Class(class)) => Ok(class),
        _ => Err(Error::Eval(format!("type {id} is not a class"))),
    }
}

/// Enumerate the dynamic class's fields, starting with its oldest ancestor.
pub(crate) fn members_in_order<'a>(
    program: &'a Program,
    name: &str,
) -> Result<impl Iterator<Item = &'a Member>> {
    let (_, mut current) = program
        .class_named(name)
        .ok_or_else(|| Error::Eval(format!("no DWARF type for dynamic class {name}")))?;
    let mut hierarchy = Vec::new();
    loop {
        if hierarchy.len() >= program.types.len() {
            return Err(Error::Eval(format!("cyclic inheritance for {name}")));
        }
        hierarchy.push(current);
        let Some(parent) = current.parent else { break };
        current = class(program, parent)?;
    }

    Ok(hierarchy.into_iter().rev().flat_map(|class| &class.members))
}

fn render_object(mem: &mut dyn Memory, program: &Program, obj: Addr, name: &str) -> Result<String> {
    let mut fields = Vec::new();
    for member in members_in_order(program, name)? {
        let value = render_value(
            mem,
            program,
            member.type_id,
            at(obj, member.offset)?,
            ValueContext::ObjectField,
        )?;
        fields.push(format!("{} = {value}", member.name));
    }
    if fields.is_empty() {
        Ok(format!("{name}@<heap>"))
    } else {
        Ok(format!("{name}@<heap> ({})", fields.join(", ")))
    }
}

fn at(address: Addr, offset: u64) -> Result<Addr> {
    address
        .checked_add(offset)
        .ok_or_else(|| Error::Eval("debuggee address overflow".into()))
}

pub(crate) fn render_string(mem: &mut dyn Memory, obj: Addr) -> Result<String> {
    let length = mem.read_u32(at(obj, STRING_LENGTH_OFFSET)?)?;
    Ok(quote(&read_text(mem, at(obj, STRING_BYTES_OFFSET)?, length)?))
}

pub(crate) fn read_text(mem: &mut dyn Memory, address: Addr, size: u32) -> Result<String> {
    if address == 0 && size != 0 {
        return Err(Error::Eval("text has a null data address".into()));
    }
    // Read incrementally so a corrupt size cannot force a huge allocation
    // before discovering unreadable debuggee memory.
    let mut text = Vec::new();
    let mut chunk = [0; 4096];
    let mut done = 0;
    while done < size {
        let count = (size - done).min(chunk.len() as u32);
        let bytes = &mut chunk[..count as usize];
        mem.read(at(address, u64::from(done))?, bytes)?;
        text.try_reserve(bytes.len())
            .map_err(|_| Error::Eval("debuggee text is too large".into()))?;
        text.extend_from_slice(bytes);
        done += count;
    }
    String::from_utf8(text).map_err(|_| Error::Eval("debuggee text is not UTF-8".into()))
}

fn quote(text: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                write!(out, "\\u{{{:x}}}", u32::from(ch)).expect("writing to String cannot fail")
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Member;
    use crate::process::mock::MockProcess;

    #[test]
    fn renders_dynamic_objects_inherited_fields_strings_and_arguments() {
        fn member(name: &str, type_id: TypeId, offset: u64) -> Member {
            Member {
                name: name.into(),
                type_id,
                offset,
            }
        }
        fn object(
            name: &str,
            byte_size: u64,
            parent: Option<TypeId>,
            members: Vec<Member>,
        ) -> Type {
            Type::Class(ClassType {
                name: name.into(),
                byte_size,
                parent,
                members,
            })
        }
        let types = vec![
            Type::Int,
            Type::Bool,
            Type::Pointer { pointee: 3 },
            object("Base", 24, None, vec![member("count", 0, 16)]),
            object(
                "Child",
                48,
                Some(3),
                vec![
                    member("flag", 1, 24),
                    member("label", 5, 32),
                    member("ref", 2, 40),
                ],
            ),
            Type::Pointer { pointee: 6 },
            object("String", 16, None, vec![]),
        ];
        let program = Program {
            types,
            ..Program::default()
        };
        let mut mem = MockProcess::default();
        mem.map_zeroed(0x10, 0x500);
        put(&mut mem, 0x10, &0x100_u64.to_le_bytes());
        put(&mut mem, 0x18, &0_u64.to_le_bytes());
        put(&mut mem, 0x100, &0x200_u64.to_le_bytes());
        put(&mut mem, 0x110, &(-7_i32).to_le_bytes());
        put(&mut mem, 0x118, &[2]);
        put(&mut mem, 0x120, &0x400_u64.to_le_bytes());
        put(&mut mem, 0x128, &0x100_u64.to_le_bytes());
        put(&mut mem, 0x200, &0x300_u64.to_le_bytes());
        put(&mut mem, 0x208, &5_u32.to_le_bytes());
        put(&mut mem, 0x300, b"Child");
        let label = "a\"é\\\n".as_bytes();
        put(&mut mem, 0x410, &(label.len() as u32).to_le_bytes());
        put(&mut mem, 0x414, label);
        assert_eq!(
            render_at(&mut mem, &program, 2, 0x10, RenderMode::Full).unwrap(),
            "Child@<heap> (count = -7, flag = true, label = \"a\\\"é\\\\\\n\", ref = Child@<heap>)"
        );
        assert_eq!(
            render_at(&mut mem, &program, 2, 0x10, RenderMode::Arg).unwrap(),
            "<heap>"
        );
        assert_eq!(
            render_at(&mut mem, &program, 2, 0x18, RenderMode::Full).unwrap(),
            "null"
        );
        assert_eq!(render_register(u64::MAX), "-1");
        let mut empty_class_program = program;
        if let Type::Class(child) = &mut empty_class_program.types[4] {
            child.parent = None;
            child.members.clear();
        }
        assert_eq!(
            render_at(&mut mem, &empty_class_program, 2, 0x10, RenderMode::Full).unwrap(),
            "Child@<heap>"
        );
    }

    fn put(mem: &mut MockProcess, addr: Addr, bytes: &[u8]) {
        use crate::process::Process as _;
        mem.write(addr, bytes).unwrap();
    }
}
