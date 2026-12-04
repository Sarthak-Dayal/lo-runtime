//! Native reflection records. The layouts match the runtime's repr(C)
//! structs in rust/src/reflect.rs and use ClassLayout for field offsets.

use std::collections::HashMap;

use crate::ast::Type;
use crate::layout::{ClassLayout, NATIVE};
use crate::symbols;
use crate::type_checker::{ClassInfo, ClassKind, ClassTable};

use super::statics::read_only;
use super::{declare, DataItem, IrType, ProgramIr, SymbolId};

pub(super) fn define(
    program: &mut ProgramIr,
    classes: &ClassTable,
    layouts: &HashMap<String, ClassLayout>,
    constructors: bool,
) -> Result<(), String> {
    let mut table = vec![DataItem::U32(0), DataItem::Zero(4)];
    let mut count = 0usize;
    for class in classes.class_names() {
        let info = classes.get(class).expect("class from class_names");
        if info.kind != ClassKind::User {
            continue;
        }
        let descriptor = DataItem::Addr(class_descriptor(program, class)?);
        let prefix = format!("lo_reflect_class_{}_{class}", class.len());
        let layout = &layouts[class];
        let fields = field_records(program, &prefix, layout)?;
        let (ctor_count, ctors) = if constructors {
            (
                count_items(info.constructors().len())?,
                ctor_records(program, &prefix, class, info)?,
            )
        } else {
            (0, DataItem::Zero(NATIVE.ptr))
        };
        let meta = read_only(
            program,
            &prefix,
            NATIVE.ptr,
            vec![
                descriptor.clone(),
                DataItem::U32(count_items(layout.fields.len())?),
                // The method count and pointer are populated by the invocation work.
                DataItem::U32(0),
                fields,
                DataItem::Zero(NATIVE.ptr),
                DataItem::U32(ctor_count),
                DataItem::Zero(4),
                ctors,
            ],
        )?;
        table.extend([descriptor, DataItem::Addr(meta)]);
        count += 1;
    }
    table[0] = DataItem::U32(count_items(count)?);
    read_only(program, symbols::REFLECTION_CLASSES, NATIVE.ptr, table)?;
    Ok(())
}

fn field_records(
    program: &mut ProgramIr,
    prefix: &str,
    layout: &ClassLayout,
) -> Result<DataItem, String> {
    let mut fields = Vec::new();
    for field in &layout.fields {
        // Inherited fields reuse the spelling emitted for their declaring class.
        let name_symbol = format!(
            "lo_reflect_field_{}_{}_{}_{}",
            field.owner.len(),
            field.owner,
            field.name.len(),
            field.name
        );
        let name = match program.find_symbol(&name_symbol) {
            Some(name) => name,
            None => read_only(
                program,
                &name_symbol,
                1,
                vec![DataItem::Bytes(field.name.as_bytes().to_vec())],
            )?,
        };
        fields.extend([
            DataItem::Addr(name),
            DataItem::U32(count_items(field.name.len())?),
            DataItem::U32(field.offset),
            type_tag(program, Some(&field.ty))?,
        ]);
    }
    array_pointer(program, &format!("{prefix}_fields"), fields)
}

fn ctor_records(
    program: &mut ProgramIr,
    prefix: &str,
    class: &str,
    info: &ClassInfo,
) -> Result<DataItem, String> {
    let mut ctors = Vec::new();
    for ctor in info.constructors() {
        let params = ctor
            .params
            .iter()
            .map(|ty| type_tag(program, Some(ty)))
            .collect::<Result<Vec<_>, _>>()?;
        let tags = array_pointer(
            program,
            &format!("{prefix}_ctor_{}_tags", ctor.arity),
            params,
        )?;
        let params = ctor
            .params
            .iter()
            .map(|ty| declare::ir_type(ty).ok_or("IR: void constructor parameter"))
            .collect::<Result<Vec<_>, _>>()?;
        let construct = program.declare_callable(
            &symbols::construct(class, ctor.arity),
            params,
            Some(IrType::Ref),
        )?;
        ctors.extend([
            DataItem::U32(count_items(ctor.arity)?),
            DataItem::Zero(4),
            tags,
            DataItem::Addr(construct),
        ]);
    }
    array_pointer(program, &format!("{prefix}_ctors"), ctors)
}

fn array_pointer(
    program: &mut ProgramIr,
    name: &str,
    items: Vec<DataItem>,
) -> Result<DataItem, String> {
    if items.is_empty() {
        Ok(DataItem::Zero(NATIVE.ptr))
    } else {
        Ok(DataItem::Addr(read_only(program, name, NATIVE.ptr, items)?))
    }
}

pub(super) fn argument_tags(
    program: &mut ProgramIr,
    types: &[Option<Type>],
) -> Result<SymbolId, String> {
    let items = types
        .iter()
        .map(|ty| type_tag(program, ty.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    let name = format!("lo_reflect_args_{}", program.data.len());
    read_only(program, &name, NATIVE.ptr, items)
}

fn type_tag(program: &ProgramIr, ty: Option<&Type>) -> Result<DataItem, String> {
    let value = match ty {
        Some(Type::Class(class)) => return class_descriptor(program, class).map(DataItem::Addr),
        Some(Type::Void) => 1,
        Some(Type::Int) => 2,
        Some(Type::Bool) => 3,
        Some(Type::String) => 4,
        None => 5,
    };
    Ok(DataItem::Word(value))
}

fn class_descriptor(program: &ProgramIr, class: &str) -> Result<SymbolId, String> {
    program
        .find_symbol(&symbols::class_descriptor(class))
        .ok_or_else(|| format!("IR: missing descriptor for {class}"))
}

fn count_items(len: usize) -> Result<u32, String> {
    u32::try_from(len).map_err(|_| "IR: reflection table exceeds u32 range".into())
}
