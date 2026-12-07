//! Native reflection records. The layouts match the runtime's repr(C)
//! structs in rust/src/reflect.rs and use ClassLayout for field offsets.

use std::collections::HashMap;

use crate::ast::Type;
use crate::layout::{ClassLayout, NATIVE};
use crate::symbols;
use crate::type_checker::{ClassInfo, ClassKind, ClassTable, ReflectionUses};

use super::statics::read_only;
use super::{declare, DataItem, IrType, ProgramIr, SymbolId};

// These flags and the index format are shared with rust/src/reflect.rs.
const CLASS_NAME_INDEX: u32 = 1 << 1;
const FIELD_NAME_INDEX: u32 = 1 << 0;
const METHOD_NAME_INDEX: u32 = 1 << 1;
const CTOR_ARITY_INDEX: u32 = 1 << 2;
const MIN_INDEXED_RECORDS: usize = 32;
const EMPTY_INDEX_SLOT: u32 = u32::MAX;

fn name_hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Append a half-full, open-addressed index of record ordinals. Readers that
/// enumerate the records continue to use the original count and order.
fn append_index(
    records: &mut Vec<DataItem>,
    hashes: impl ExactSizeIterator<Item = u32>,
) -> Result<bool, String> {
    let count = hashes.len();
    if count < MIN_INDEXED_RECORDS {
        return Ok(false);
    }
    count_items(count)?;
    let capacity = count
        .checked_mul(2)
        .and_then(usize::checked_next_power_of_two)
        .ok_or_else(|| "IR: reflection index capacity overflows".to_string())?;
    let mut slots = vec![EMPTY_INDEX_SLOT; capacity];
    let mask = capacity - 1;
    for (ordinal, hash) in hashes.enumerate() {
        let mut slot = hash as usize & mask;
        while slots[slot] != EMPTY_INDEX_SLOT {
            slot = (slot + 1) & mask;
        }
        slots[slot] = ordinal as u32;
    }
    records.extend(slots.into_iter().map(DataItem::U32));
    Ok(true)
}

pub(super) fn define(
    program: &mut ProgramIr,
    classes: &ClassTable,
    layouts: &HashMap<String, ClassLayout>,
    uses: ReflectionUses,
) -> Result<(), String> {
    let mut table = vec![DataItem::U32(0), DataItem::Zero(4)];
    let mut class_hashes = Vec::new();
    for class in classes.class_names() {
        let info = classes.get(class).expect("class from class_names");
        if info.kind != ClassKind::User {
            continue;
        }
        let descriptor = DataItem::Addr(class_descriptor(program, class)?);
        let prefix = format!("lo_reflect_class_{}_{class}", class.len());
        let layout = &layouts[class];
        let (fields, field_index) =
            field_records(program, &prefix, layout, uses.getfield || uses.setfield)?;
        let (method_count, methods, method_index) = if uses.invoke || uses.reflect_info {
            let (methods, index) = method_records(program, &prefix, info, uses.invoke)?;
            (count_items(info.vtable.len())?, methods, index)
        } else {
            (0, DataItem::Zero(NATIVE.ptr), 0)
        };
        let (ctor_count, ctors, ctor_index) = if uses.new_instance {
            let (ctors, index) = ctor_records(program, &prefix, class, info)?;
            (count_items(info.constructors().len())?, ctors, index)
        } else {
            (0, DataItem::Zero(NATIVE.ptr), 0)
        };
        let meta = read_only(
            program,
            &prefix,
            NATIVE.ptr,
            vec![
                descriptor.clone(),
                DataItem::U32(count_items(layout.fields.len())?),
                DataItem::U32(method_count),
                fields,
                methods,
                DataItem::U32(ctor_count),
                DataItem::U32(field_index | method_index | ctor_index),
                ctors,
            ],
        )?;
        table.extend([descriptor, DataItem::Addr(meta)]);
        class_hashes.push(name_hash(class.as_bytes()));
    }
    table[0] = DataItem::U32(count_items(class_hashes.len())?);
    if append_index(&mut table, class_hashes.into_iter())? {
        table[1] = DataItem::U32(CLASS_NAME_INDEX);
    }
    read_only(program, symbols::REFLECTION_CLASSES, NATIVE.ptr, table)?;
    Ok(())
}

fn field_records(
    program: &mut ProgramIr,
    prefix: &str,
    layout: &ClassLayout,
    lookup_by_name: bool,
) -> Result<(DataItem, u32), String> {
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
    let indexed = lookup_by_name
        && append_index(
            &mut fields,
            layout
                .fields
                .iter()
                .map(|field| name_hash(field.name.as_bytes())),
        )?;
    let fields = array_pointer(program, &format!("{prefix}_fields"), fields)?;
    Ok((fields, if indexed { FIELD_NAME_INDEX } else { 0 }))
}

/// One record per vtable slot, in slot order, so an inherited or overridden
/// method appears once. The code pointer is the implementation this class's
/// vtable holds, so the runtime never reads the vtable itself.
fn method_records(
    program: &mut ProgramIr,
    prefix: &str,
    info: &ClassInfo,
    lookup_by_name: bool,
) -> Result<(DataItem, u32), String> {
    let mut methods = Vec::new();
    for method in &info.vtable {
        let entry = &info.effective_methods[method];
        let sig = &entry.sig;
        let name_symbol = format!("lo_reflect_method_name_{}_{method}", method.len());
        let name = match program.find_symbol(&name_symbol) {
            Some(name) => name,
            None => read_only(
                program,
                &name_symbol,
                1,
                vec![DataItem::Bytes(method.as_bytes().to_vec())],
            )?,
        };
        let params = sig
            .params
            .iter()
            .map(|ty| type_tag(program, Some(ty)))
            .collect::<Result<Vec<_>, _>>()?;
        let tags = array_pointer(
            program,
            &format!("{prefix}_method_{}_{method}_tags", method.len()),
            params,
        )?;
        let code = program.declare_method(&entry.owner, sig)?;
        methods.extend([
            DataItem::Addr(name),
            DataItem::U32(count_items(method.len())?),
            DataItem::U32(count_items(sig.params.len())?),
            type_tag(program, Some(&sig.return_type))?,
            tags,
            DataItem::Addr(code),
        ]);
    }
    let indexed = lookup_by_name
        && append_index(
            &mut methods,
            info.vtable
                .iter()
                .map(|method| name_hash(method.as_bytes())),
        )?;
    let methods = array_pointer(program, &format!("{prefix}_methods"), methods)?;
    Ok((methods, if indexed { METHOD_NAME_INDEX } else { 0 }))
}

fn ctor_records(
    program: &mut ProgramIr,
    prefix: &str,
    class: &str,
    info: &ClassInfo,
) -> Result<(DataItem, u32), String> {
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
    let indexed = append_index(
        &mut ctors,
        info.constructors().iter().map(|ctor| {
            // The arity was checked when we emitted its u32 record.
            name_hash(&(ctor.arity as u32).to_le_bytes())
        }),
    )?;
    let ctors = array_pointer(program, &format!("{prefix}_ctors"), ctors)?;
    Ok((ctors, if indexed { CTOR_ARITY_INDEX } else { 0 }))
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
