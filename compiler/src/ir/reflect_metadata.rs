//! Native reflection records. The layouts match the runtime's repr(C)
//! structs in rust/src/reflect.rs and use ClassLayout for field offsets.

use std::collections::{hash_map::Entry, HashMap};

use crate::ast::Type;
use crate::layout::{ClassLayout, NATIVE};
use crate::symbols;
use crate::type_checker::{ClassInfo, ClassKind, ClassTable, ReflectionUses};

use super::statics::read_only;
use super::{declare, DataItem, IrType, ProgramIr, SymbolId};

type MetadataArrays = HashMap<Vec<DataItem>, SymbolId>;

// Class-table header flag shared with rust/src/reflect.rs.
const CLASS_NAMES_SORTED: u32 = 1;

#[derive(PartialEq, Eq, Hash)]
struct FieldKey<'a> {
    name: &'a str,
    ty: &'a Type,
    offset: u32,
}

pub(super) fn define(
    program: &mut ProgramIr,
    classes: &ClassTable,
    layouts: &HashMap<String, ClassLayout>,
    uses: ReflectionUses,
) -> Result<(), String> {
    let mut table = vec![DataItem::U32(0), DataItem::U32(CLASS_NAMES_SORTED)];
    let mut class_names = classes.class_names().iter().collect::<Vec<_>>();
    class_names.sort_unstable();
    let mut count = 0usize;
    let mut arrays = MetadataArrays::new();
    let mut field_arrays = HashMap::new();
    let needs_fields = uses.allocate || uses.getfield || uses.setfield || uses.reflect_info;
    for class in class_names {
        let info = classes.get(class).expect("class from class_names");
        if info.kind != ClassKind::User {
            continue;
        }
        let descriptor = DataItem::Addr(class_descriptor(program, class)?);
        let prefix = format!("lo_reflect_class_{}_{class}", class.len());
        let layout = &layouts[class];
        let (field_count, fields) = if needs_fields {
            (
                count_items(layout.fields.len())?,
                field_records(program, &prefix, layout, &mut field_arrays)?,
            )
        } else {
            (0, DataItem::Zero(NATIVE.ptr))
        };
        let (method_count, methods) = if uses.invoke || uses.reflect_info {
            (
                count_items(info.vtable.len())?,
                method_records(program, &mut arrays, &prefix, info)?,
            )
        } else {
            (0, DataItem::Zero(NATIVE.ptr))
        };
        let (ctor_count, ctors) = if uses.new_instance {
            (
                count_items(info.constructors().len())?,
                ctor_records(program, &mut arrays, &prefix, class, info)?,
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
                DataItem::U32(field_count),
                DataItem::U32(method_count),
                fields,
                methods,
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

fn field_records<'a>(
    program: &mut ProgramIr,
    prefix: &str,
    layout: &'a ClassLayout,
    arrays: &mut HashMap<Vec<FieldKey<'a>>, SymbolId>,
) -> Result<DataItem, String> {
    if layout.fields.is_empty() {
        return Ok(DataItem::Zero(NATIVE.ptr));
    }
    // An ordered field layout describes every FieldMeta record, regardless of
    // whether a field was inherited or declared independently.
    let key = layout
        .fields
        .iter()
        .map(|field| FieldKey {
            name: &field.name,
            ty: &field.ty,
            offset: field.offset,
        })
        .collect();
    let entry = match arrays.entry(key) {
        Entry::Occupied(entry) => return Ok(DataItem::Addr(*entry.get())),
        Entry::Vacant(entry) => entry,
    };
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
    let symbol = read_only(program, &format!("{prefix}_fields"), NATIVE.ptr, fields)?;
    entry.insert(symbol);
    Ok(DataItem::Addr(symbol))
}

/// One record per vtable slot, in slot order, so an inherited or overridden
/// method appears once. The code pointer is the implementation this class's
/// vtable holds, so the runtime never reads the vtable itself.
fn method_records(
    program: &mut ProgramIr,
    arrays: &mut MetadataArrays,
    prefix: &str,
    info: &ClassInfo,
) -> Result<DataItem, String> {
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
            arrays,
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
    array_pointer(program, arrays, &format!("{prefix}_methods"), methods)
}

fn ctor_records(
    program: &mut ProgramIr,
    arrays: &mut MetadataArrays,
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
            arrays,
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
    array_pointer(program, arrays, &format!("{prefix}_ctors"), ctors)
}

// A subclass may have the same fields and method implementations as its parent.
// Compare relocations as well as literals so overridden methods keep their code.
fn array_pointer(
    program: &mut ProgramIr,
    arrays: &mut MetadataArrays,
    name: &str,
    items: Vec<DataItem>,
) -> Result<DataItem, String> {
    if items.is_empty() {
        Ok(DataItem::Zero(NATIVE.ptr))
    } else if let Some(&symbol) = arrays.get(&items) {
        Ok(DataItem::Addr(symbol))
    } else {
        let symbol = read_only(program, name, NATIVE.ptr, items.clone())?;
        arrays.insert(items, symbol);
        Ok(DataItem::Addr(symbol))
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
