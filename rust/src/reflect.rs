//! Native LO-5 allocation, constructor validation and method lookup.
//! The compiler emits these records into read-only data and passes the table
//! explicitly. The runtime archive also links into reflection-free programs.

use core::ffi::c_void;
use core::mem::{offset_of, size_of};

use crate::abort::runtime_abort;
use crate::alloc::lo_alloc;
use crate::cast::descriptor_is_subtype;
use crate::descriptors::LO_EMPTY_STRING;
use crate::exit_codes::{EXIT_NULL_DISPATCH, EXIT_REFLECT};
use crate::gc::lo_gc_write_barrier;
use crate::object::{ClassDescriptor, Object};
use crate::string_ops;

// Small addresses represent primitive/null tags. Class tags are the actual
// aligned descriptor pointers, including their linker relocations.
type TypeTag = *const ClassDescriptor;
const STRING_TAG: usize = 4;
const NULL_TAG: usize = 5;
const FIRST_CLASS_TAG: usize = 8;

// The emitter and runtime agree on the flags and trailing u32 index layout.
const CLASS_NAMES_SORTED: u32 = 1 << 0;
const CLASS_NAME_INDEX: u32 = 1 << 1;
const FIELD_NAME_INDEX: u32 = 1 << 0;
const METHOD_NAME_INDEX: u32 = 1 << 1;
const CTOR_ARITY_INDEX: u32 = 1 << 2;

#[repr(C)]
pub(crate) struct ClassTable {
    count: u32,
    flags: u32,
    entries: [ClassEntry; 0],
}

#[repr(C)]
struct ClassEntry {
    descriptor: *const ClassDescriptor,
    meta: *const ClassMeta,
}

#[repr(C)]
pub(crate) struct ClassMeta {
    descriptor: *const ClassDescriptor,
    field_count: u32,
    method_count: u32,
    fields: *const FieldMeta,
    methods: *const MethodMeta,
    ctor_count: u32,
    indexes: u32,
    ctors: *const CtorMeta,
}

#[repr(C)]
struct FieldMeta {
    name: *const u8,
    name_len: u32,
    offset: u32,
    tag: TypeTag,
}

/// One vtable slot of the class, in slot order. `code` is the implementation
/// that this class's vtable holds for the slot.
#[repr(C)]
struct MethodMeta {
    name: *const u8,
    name_len: u32,
    arity: u32,
    return_tag: TypeTag,
    param_tags: *const TypeTag,
    code: *const c_void,
}

#[repr(C)]
struct CtorMeta {
    arity: u32,
    reserved: u32,
    param_tags: *const TypeTag,
    construct: *const c_void,
}

// The other half of this ABI is compiler/src/ir/reflect_metadata.rs.
const _: () = {
    assert!(offset_of!(ClassTable, entries) == 8);
    assert!(size_of::<ClassEntry>() == 16);
    assert!(offset_of!(ClassEntry, meta) == 8);
    assert!(size_of::<ClassMeta>() == 48);
    assert!(offset_of!(ClassMeta, field_count) == 8);
    assert!(offset_of!(ClassMeta, method_count) == 12);
    assert!(offset_of!(ClassMeta, fields) == 16);
    assert!(offset_of!(ClassMeta, methods) == 24);
    assert!(offset_of!(ClassMeta, ctor_count) == 32);
    assert!(offset_of!(ClassMeta, indexes) == 36);
    assert!(offset_of!(ClassMeta, ctors) == 40);
    assert!(size_of::<FieldMeta>() == 24);
    assert!(offset_of!(FieldMeta, name_len) == 8);
    assert!(offset_of!(FieldMeta, offset) == 12);
    assert!(offset_of!(FieldMeta, tag) == 16);
    assert!(size_of::<MethodMeta>() == 40);
    assert!(offset_of!(MethodMeta, name_len) == 8);
    assert!(offset_of!(MethodMeta, arity) == 12);
    assert!(offset_of!(MethodMeta, return_tag) == 16);
    assert!(offset_of!(MethodMeta, param_tags) == 24);
    assert!(offset_of!(MethodMeta, code) == 32);
    assert!(size_of::<CtorMeta>() == 24);
    assert!(offset_of!(CtorMeta, param_tags) == 8);
    assert!(offset_of!(CtorMeta, construct) == 16);
};

#[derive(Debug, PartialEq)]
enum Failure {
    NullReceiver,
    UnknownClass,
    UnknownMethod,
    UnknownField,
    TypeMismatch,
    ValueTypeMismatch,
    ArityMismatch,
    ArgumentTypeMismatch,
}

/// A null invoke, getfield or setfield receiver exits 102, like ordinary null
/// dispatch; every other failure exits 140. reflect(null) does not come
/// through here and keeps 140 (see `lo_reflect_class`).
#[cold]
fn abort(failure: Failure) -> ! {
    let code = match failure {
        Failure::NullReceiver => EXIT_NULL_DISPATCH,
        _ => EXIT_REFLECT,
    };
    let msg = match failure {
        Failure::NullReceiver => "lo_reflect: null receiver",
        Failure::UnknownClass => "lo_reflect: unknown class",
        Failure::UnknownMethod => "lo_reflect: unknown method",
        Failure::UnknownField => "lo_reflect: unknown field",
        Failure::TypeMismatch => "lo_reflect: type mismatch",
        Failure::ValueTypeMismatch => "lo_reflect: value type mismatch",
        Failure::ArityMismatch => "lo_reflect: arity mismatch",
        Failure::ArgumentTypeMismatch => "lo_reflect: argument type mismatch",
    };
    runtime_abort(msg, code)
}

/// Read a compiler-emitted static array. A zero count permits a null pointer.
///
/// # Safety
/// For a nonzero count, data must point to that many aligned, immutable elements
/// in the linked binary's static storage.
unsafe fn records<T>(data: *const T, len: u32) -> &'static [T] {
    if len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(data, len as usize)
    }
}

fn name_hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

// Indexed arrays end with twice their count (rounded up to a power of two)
// of u32 slots. Use the original data pointer for the trailing array.
unsafe fn index_slots<T>(data: *const T, count: u32, indexed: bool) -> &'static [u32] {
    if !indexed {
        return &[];
    }
    let count = count as usize;
    let capacity = (count * 2).next_power_of_two();
    core::slice::from_raw_parts(data.add(count).cast::<u32>(), capacity)
}

fn find_record<'a, T>(
    entries: &'a [T],
    slots: &[u32],
    hash: impl FnOnce() -> u32,
    mut matches: impl FnMut(&T) -> bool,
) -> Option<&'a T> {
    if slots.is_empty() {
        return entries.iter().find(|entry| matches(entry));
    }

    let mask = slots.len() - 1;
    let mut slot = hash() as usize & mask;
    for _ in 0..slots.len() {
        // Empty slots use u32::MAX, outside the range of record ordinals.
        let entry = entries.get(slots[slot] as usize)?;
        if matches(entry) {
            return Some(entry);
        }
        slot = (slot + 1) & mask;
    }
    None
}

unsafe fn class_entry_data(table: *const ClassTable) -> *const ClassEntry {
    table.byte_add(offset_of!(ClassTable, entries)).cast()
}

unsafe fn class_name(descriptor: *const ClassDescriptor) -> &'static [u8] {
    records((*descriptor).name, (*descriptor).name_len)
}

unsafe fn find_class_by_name(table: *const ClassTable, name: &[u8]) -> Option<&'static ClassEntry> {
    let data = class_entry_data(table);
    let count = (*table).count;
    let entries = records(data, count);
    let slots = index_slots(data, count, (*table).flags & CLASS_NAME_INDEX != 0);
    // Accept compiler tables from the sorted-table implementation too.
    if slots.is_empty() && (*table).flags & CLASS_NAMES_SORTED != 0 && entries.len() >= 32 {
        let (first, rest) = entries.split_first()?;
        if class_name(first.descriptor) == name {
            return Some(first);
        }
        return rest
            .binary_search_by(|entry| class_name(entry.descriptor).cmp(name))
            .ok()
            .map(|index| &rest[index]);
    }
    find_record(
        entries,
        slots,
        || name_hash(name),
        |entry| class_name(entry.descriptor) == name,
    )
}

unsafe fn class_metadata(
    table: *const ClassTable,
    descriptor: *const ClassDescriptor,
) -> Option<&'static ClassMeta> {
    let entry = if (*table).flags & CLASS_NAME_INDEX != 0 {
        find_class_by_name(table, class_name(descriptor))
            .filter(|entry| core::ptr::eq(entry.descriptor, descriptor))?
    } else {
        records(class_entry_data(table), (*table).count)
            .iter()
            .find(|entry| core::ptr::eq(entry.descriptor, descriptor))?
    };
    Some(&*entry.meta)
}

unsafe fn resolve_class(
    table: *const ClassTable,
    name: *const Object,
    wanted: *const ClassDescriptor,
) -> &'static ClassMeta {
    let name = string_ops::bytes(name);
    let entry = find_class_by_name(table, name).unwrap_or_else(|| abort(Failure::UnknownClass));
    if !descriptor_is_subtype(entry.descriptor, wanted) {
        abort(Failure::TypeMismatch);
    }
    &*entry.meta
}

/// Allocate the named class with language defaults.
///
/// # Safety
/// The table and wanted descriptor must be valid compiler-emitted data. Name
/// must be a live LO String. The caller must have initialized the runtime.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_allocate(
    table: *const ClassTable,
    name: *const Object,
    wanted: *const ClassDescriptor,
) -> *mut Object {
    // Keep only static metadata across lo_alloc, which can move the name.
    let meta = resolve_class(table, name, wanted);
    let object = lo_alloc(meta.descriptor);
    let empty = core::ptr::addr_of!(LO_EMPTY_STRING)
        .cast_mut()
        .cast::<Object>();
    for field in records(meta.fields, meta.field_count) {
        if field.tag.addr() == STRING_TAG {
            lo_gc_write_barrier(object, field.offset, empty);
        }
    }
    object
}

unsafe fn compatible(actual: TypeTag, param: TypeTag) -> bool {
    actual == param
        || (param.addr() >= FIRST_CLASS_TAG
            && (actual.addr() == NULL_TAG
                || (actual.addr() >= FIRST_CLASS_TAG && descriptor_is_subtype(actual, param))))
}

/// Validate a constructor request and return the address of its code-pointer cell.
///
/// # Safety
/// The table and wanted descriptor must be valid compiler-emitted data. Name
/// must be a live LO String. The argument tags must be an array of argc static
/// tags emitted by the compiler.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_constructor(
    table: *const ClassTable,
    name: *const Object,
    wanted: *const ClassDescriptor,
    arg_tags: *const TypeTag,
    argc: i32,
) -> *const *const c_void {
    let meta = resolve_class(table, name, wanted);
    let argc = u32::try_from(argc).unwrap_or_else(|_| abort(Failure::ArityMismatch));
    let ctors = records(meta.ctors, meta.ctor_count);
    let slots = index_slots(
        meta.ctors,
        meta.ctor_count,
        meta.indexes & CTOR_ARITY_INDEX != 0,
    );
    let ctor = find_record(
        ctors,
        slots,
        || name_hash(&argc.to_le_bytes()),
        |ctor| ctor.arity == argc,
    )
    .unwrap_or_else(|| abort(Failure::ArityMismatch));
    let compatible_args = records(arg_tags, argc)
        .iter()
        .zip(records(ctor.param_tags, argc))
        .all(|(&actual, &param)| compatible(actual, param));
    if !compatible_args {
        abort(Failure::ArgumentTypeMismatch);
    }
    core::ptr::addr_of!(ctor.construct)
}

/// Validate an invoke request and return the address of the method's code
/// cell. `tags[0]` is the requested return type and `tags[1..=argc]` are the
/// actuals' static types.
///
/// # Safety
/// The table must be valid compiler-emitted data. Receiver must be null or a
/// live LO object of a user class, and name a live LO String. The tags must be
/// an array of argc + 1 static tags emitted by the compiler.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    tags: *const TypeTag,
    argc: i32,
) -> *const *const c_void {
    if receiver.is_null() {
        // Like ordinary method dispatch, but only after all operands were evaluated.
        abort(Failure::NullReceiver);
    }
    let class = (*receiver).class_descriptor;
    let meta = class_metadata(table, class).unwrap_or_else(|| abort(Failure::UnknownMethod));
    let name = string_ops::bytes(name);
    let methods = records(meta.methods, meta.method_count);
    let slots = index_slots(
        meta.methods,
        meta.method_count,
        meta.indexes & METHOD_NAME_INDEX != 0,
    );
    let method = find_record(
        methods,
        slots,
        || name_hash(name),
        |method| name == records(method.name, method.name_len),
    )
    .unwrap_or_else(|| abort(Failure::UnknownMethod));
    if *tags != method.return_tag {
        abort(Failure::TypeMismatch);
    }
    let argc = u32::try_from(argc).unwrap_or_else(|_| abort(Failure::ArityMismatch));
    if argc != method.arity {
        abort(Failure::ArityMismatch);
    }
    let compatible_args = records(tags.add(1), argc)
        .iter()
        .zip(records(method.param_tags, argc))
        .all(|(&actual, &param)| compatible(actual, param));
    if !compatible_args {
        abort(Failure::ArgumentTypeMismatch);
    }
    core::ptr::addr_of!(method.code)
}

/// Find an object's runtime metadata before allocating ReflectInfo.
///
/// # Safety
/// `table` is compiler-emitted static data; `receiver` is null or a live user object.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_class(
    table: *const ClassTable,
    receiver: *const Object,
) -> *const ClassMeta {
    if receiver.is_null() {
        runtime_abort("lo_reflect: null receiver", EXIT_REFLECT);
    }
    class_metadata(table, (*receiver).class_descriptor)
        .unwrap_or_else(|| abort(Failure::UnknownClass))
}

// getfield/setfield. The checks return a Failure instead of aborting so unit
// tests can see them; only the exported helpers abort. None of this
// allocates, so no collection can move the receiver, name or value mid-call.

/// Checks 2 and 3: a field with this name exists, and its declared type is the
/// requested one (equal tags, or for a class, the requested class or a subclass).
///
/// # Safety
/// Each field's name and tag must be valid compiler-emitted data.
unsafe fn find_field<'a>(
    fields: &'a [FieldMeta],
    slots: &[u32],
    name: &[u8],
    wanted: TypeTag,
) -> Result<&'a FieldMeta, Failure> {
    // Field names are unique along a class chain (no field shadowing in LO).
    let field = find_record(
        fields,
        slots,
        || name_hash(name),
        |field| name == records(field.name, field.name_len),
    )
    .ok_or(Failure::UnknownField)?;
    if compatible(field.tag, wanted) {
        Ok(field)
    } else {
        Err(Failure::TypeMismatch)
    }
}

/// Check 4 for a reference field: the value is null or its runtime class is
/// the field's declared class or a subclass. String fields need no check, since
/// the type checker already proved the value is a String.
unsafe fn check_value(field: &FieldMeta, value: *const Object) -> Result<(), Failure> {
    if field.tag.addr() < FIRST_CLASS_TAG || value.is_null() {
        return Ok(());
    }
    if descriptor_is_subtype((*value).class_descriptor, field.tag) {
        Ok(())
    } else {
        Err(Failure::ValueTypeMismatch)
    }
}

/// Checks 1 to 3 in the FSD's order. `wanted` is a one-element tag array that
/// holds the requested type.
unsafe fn resolve_field(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    wanted: *const TypeTag,
) -> Result<&'static FieldMeta, Failure> {
    if receiver.is_null() {
        return Err(Failure::NullReceiver);
    }
    let class = (*receiver).class_descriptor;
    let meta = class_metadata(table, class).ok_or(Failure::UnknownClass)?;
    let slots = index_slots(
        meta.fields,
        meta.field_count,
        meta.indexes & FIELD_NAME_INDEX != 0,
    );
    find_field(
        records(meta.fields, meta.field_count),
        slots,
        string_ops::bytes(name),
        *wanted,
    )
}

unsafe fn field_or_abort(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    wanted: *const TypeTag,
) -> &'static FieldMeta {
    resolve_field(table, receiver, name, wanted).unwrap_or_else(|failure| abort(failure))
}

/// Address of `field`'s slot inside `receiver`.
unsafe fn slot<T>(receiver: *const Object, field: &FieldMeta) -> *mut T {
    receiver
        .cast_mut()
        .byte_add(field.offset as usize)
        .cast::<T>()
}

/// `getfield(int, receiver, name)`.
///
/// # Safety
/// `table` and `wanted` are compiler-emitted static data, `receiver` is null or
/// a live user object, and `name` is a live String.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_getfield_int(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    wanted: *const TypeTag,
) -> i32 {
    let field = field_or_abort(table, receiver, name, wanted);
    *slot::<i32>(receiver, field)
}

/// `getfield(bool, receiver, name)`. Bools are stored as 32-bit 0 or 1.
///
/// # Safety
/// As for [`lo_reflect_getfield_int`].
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_getfield_bool(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    wanted: *const TypeTag,
) -> bool {
    let field = field_or_abort(table, receiver, name, wanted);
    *slot::<i32>(receiver, field) != 0
}

/// `getfield(T, receiver, name)` for a String or class T.
///
/// # Safety
/// As for [`lo_reflect_getfield_int`].
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_getfield_ref(
    table: *const ClassTable,
    receiver: *const Object,
    name: *const Object,
    wanted: *const TypeTag,
) -> *mut Object {
    let field = field_or_abort(table, receiver, name, wanted);
    *slot::<*mut Object>(receiver, field)
}

/// `setfield(int, receiver, name, value)`.
///
/// # Safety
/// As for [`lo_reflect_getfield_int`].
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_setfield_int(
    table: *const ClassTable,
    receiver: *mut Object,
    name: *const Object,
    wanted: *const TypeTag,
    value: i32,
) {
    let field = field_or_abort(table, receiver, name, wanted);
    *slot::<i32>(receiver, field) = value;
}

/// `setfield(bool, receiver, name, value)`.
///
/// # Safety
/// As for [`lo_reflect_getfield_int`].
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_setfield_bool(
    table: *const ClassTable,
    receiver: *mut Object,
    name: *const Object,
    wanted: *const TypeTag,
    value: bool,
) {
    let field = field_or_abort(table, receiver, name, wanted);
    *slot::<i32>(receiver, field) = i32::from(value);
}

/// `setfield(T, receiver, name, value)` for a String or class T. The store goes
/// through the write barrier only after every check passes.
///
/// # Safety
/// As for [`lo_reflect_getfield_int`]; `value` is null or a live object.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_setfield_ref(
    table: *const ClassTable,
    receiver: *mut Object,
    name: *const Object,
    wanted: *const TypeTag,
    value: *mut Object,
) {
    let field = field_or_abort(table, receiver, name, wanted);
    check_value(field, value).unwrap_or_else(|failure| abort(failure));
    lo_gc_write_barrier(receiver, field.offset, value);
}

// Query helpers only borrow immutable, static metadata. A String result may
// allocate and collect, but no managed input pointer survives that allocation.
unsafe fn descriptor_name(descriptor: *const ClassDescriptor) -> *mut Object {
    if descriptor.is_null() {
        return core::ptr::addr_of!(LO_EMPTY_STRING).cast_mut().cast();
    }
    string_ops::lo_string_new((*descriptor).name, (*descriptor).name_len)
}

unsafe fn type_name(tag: TypeTag) -> *mut Object {
    let text: &[u8] = match tag.addr() {
        1 => b"void",
        2 => b"int",
        3 => b"bool",
        STRING_TAG => b"String",
        value if value >= FIRST_CLASS_TAG => return descriptor_name(tag),
        _ => abort(Failure::TypeMismatch),
    };
    string_ops::lo_string_new(text.as_ptr(), text.len() as u32)
}

fn count(value: u32) -> i32 {
    i32::try_from(value)
        .unwrap_or_else(|_| runtime_abort("lo_reflect: count overflow", EXIT_REFLECT))
}

fn indexed<T>(items: &[T], index: i32) -> &T {
    usize::try_from(index)
        .ok()
        .and_then(|i| items.get(i))
        .unwrap_or_else(|| runtime_abort("lo_reflect: index out of range", EXIT_REFLECT))
}

unsafe fn field(meta: *const ClassMeta, index: i32) -> &'static FieldMeta {
    indexed(records((*meta).fields, (*meta).field_count), index)
}

unsafe fn method(meta: *const ClassMeta, index: i32) -> &'static MethodMeta {
    indexed(records((*meta).methods, (*meta).method_count), index)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_class_name(meta: *const ClassMeta) -> *mut Object {
    descriptor_name((*meta).descriptor)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_parent_name(meta: *const ClassMeta) -> *mut Object {
    descriptor_name((*(*meta).descriptor).parent)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_field_count(meta: *const ClassMeta) -> i32 {
    count((*meta).field_count)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_field_name(
    meta: *const ClassMeta,
    i: i32,
) -> *mut Object {
    let field = field(meta, i);
    string_ops::lo_string_new(field.name, field.name_len)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_field_type(
    meta: *const ClassMeta,
    i: i32,
) -> *mut Object {
    type_name(field(meta, i).tag)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method_count(meta: *const ClassMeta) -> i32 {
    count((*meta).method_count)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method_name(
    meta: *const ClassMeta,
    i: i32,
) -> *mut Object {
    let method = method(meta, i);
    string_ops::lo_string_new(method.name, method.name_len)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method_return(
    meta: *const ClassMeta,
    i: i32,
) -> *mut Object {
    type_name(method(meta, i).return_tag)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method_arity(meta: *const ClassMeta, i: i32) -> i32 {
    count(method(meta, i).arity)
}

/// # Safety
/// `meta` must point to compiler-emitted static class metadata.
#[no_mangle]
pub(crate) unsafe extern "C" fn lo_reflect_method_param_type(
    meta: *const ClassMeta,
    i: i32,
    j: i32,
) -> *mut Object {
    let method = method(meta, i);
    type_name(*indexed(records(method.param_tags, method.arity), j))
}

#[cfg(test)]
mod tests {
    //! getfield/setfield checks over hand-built metadata. These call the
    //! Result-returning checks directly, since the exported helpers abort.

    use super::*;

    const INT: TypeTag = 2 as TypeTag;
    const BOOL: TypeTag = 3 as TypeTag;
    const STRING: TypeTag = STRING_TAG as TypeTag;

    fn class(name: &'static str, parent: *const ClassDescriptor) -> ClassDescriptor {
        ClassDescriptor {
            name: name.as_ptr(),
            name_len: name.len() as u32,
            parent,
            instance_size: 0,
            pointer_offsets: core::ptr::null(),
            pointer_count: 0,
            vtable_size: 0,
            vtable: core::ptr::null(),
        }
    }

    fn field(name: &'static str, offset: u32, tag: TypeTag) -> FieldMeta {
        FieldMeta {
            name: name.as_ptr(),
            name_len: name.len() as u32,
            offset,
            tag,
        }
    }

    fn object(class: &ClassDescriptor) -> Object {
        Object {
            class_descriptor: class,
            gc_bits: 0,
            flags: 0,
        }
    }

    /// `Serial <- Node <- SubNode`, and an unrelated `Other`.
    struct Classes {
        serial: Box<ClassDescriptor>,
        node: Box<ClassDescriptor>,
        sub_node: Box<ClassDescriptor>,
        other: Box<ClassDescriptor>,
    }

    fn classes() -> Classes {
        let serial = Box::new(class("Serial", core::ptr::null()));
        let node = Box::new(class("Node", &*serial));
        let sub_node = Box::new(class("SubNode", &*node));
        let other = Box::new(class("Other", core::ptr::null()));
        Classes {
            serial,
            node,
            sub_node,
            other,
        }
    }

    fn tag(class: &ClassDescriptor) -> TypeTag {
        class
    }

    fn find<'a>(
        fields: &'a [FieldMeta],
        name: &[u8],
        wanted: TypeTag,
    ) -> Result<&'a FieldMeta, Failure> {
        // Safe here: every field above is built from static strings and real tags.
        unsafe { find_field(fields, &[], name, wanted) }
    }

    #[test]
    fn indexed_lookup_wraps_and_checks_each_candidate_key() {
        let records = ["alpha", "beta"];
        let slots = [1, u32::MAX, u32::MAX, 0];
        // Both keys start at slot 3. Looking up beta has to wrap to slot 0.
        let find = |key| find_record(&records, &slots, || 3, |entry| *entry == key);
        assert_eq!(find("alpha"), Some(&"alpha"));
        assert_eq!(find("beta"), Some(&"beta"));
        assert_eq!(find("absent"), None);
    }

    #[test]
    fn find_field_matches_by_name_and_exact_primitive_type() {
        let fields = [
            field("count", 16, INT),
            field("on", 24, BOOL),
            field("label", 32, STRING),
        ];
        assert_eq!(find(&fields, b"count", INT).unwrap().offset, 16);
        assert_eq!(find(&fields, b"on", BOOL).unwrap().offset, 24);
        assert_eq!(find(&fields, b"label", STRING).unwrap().offset, 32);
        assert_eq!(
            find(&fields, b"nope", INT).err(),
            Some(Failure::UnknownField)
        );
        assert_eq!(
            find(&fields, b"coun", INT).err(),
            Some(Failure::UnknownField)
        );
        assert_eq!(
            find(&fields, b"count", BOOL).err(),
            Some(Failure::TypeMismatch)
        );
        assert_eq!(
            find(&fields, b"label", INT).err(),
            Some(Failure::TypeMismatch)
        );
        // A String field requested as a class: tag 4 must never be followed as a
        // descriptor.
        let c = classes();
        assert_eq!(
            find(&fields, b"label", tag(&c.serial)).err(),
            Some(Failure::TypeMismatch)
        );
    }

    #[test]
    fn find_field_accepts_the_declared_class_or_an_ancestor() {
        let c = classes();
        let fields = [field("count", 16, INT), field("next", 24, tag(&c.node))];
        assert!(find(&fields, b"next", tag(&c.node)).is_ok());
        assert!(find(&fields, b"next", tag(&c.serial)).is_ok());
        let mismatch = Some(Failure::TypeMismatch);
        assert_eq!(find(&fields, b"next", tag(&c.sub_node)).err(), mismatch);
        assert_eq!(find(&fields, b"next", tag(&c.other)).err(), mismatch);
        assert_eq!(find(&fields, b"next", INT).err(), mismatch);
        assert_eq!(find(&fields, b"count", tag(&c.serial)).err(), mismatch);
    }

    #[test]
    fn check_value_requires_null_or_a_subclass_of_the_declared_class() {
        let c = classes();
        let next = field("next", 24, tag(&c.node));
        unsafe {
            assert!(check_value(&next, core::ptr::null()).is_ok());
            assert!(check_value(&next, &object(&c.node)).is_ok());
            assert!(check_value(&next, &object(&c.sub_node)).is_ok());
            let mismatch = Err(Failure::ValueTypeMismatch);
            assert_eq!(check_value(&next, &object(&c.serial)), mismatch);
            assert_eq!(check_value(&next, &object(&c.other)), mismatch);
            // A String field is never checked: the type checker already proved it.
            let label = field("label", 32, STRING);
            assert!(check_value(&label, &object(&c.other)).is_ok());
        }
    }

    #[test]
    fn resolve_field_checks_the_receiver_before_anything_else() {
        let c = classes();
        let empty = ClassTable {
            count: 0,
            flags: 0,
            entries: [],
        };
        unsafe {
            // Neither the table nor the name is read for a null receiver.
            let result = resolve_field(&empty, core::ptr::null(), core::ptr::null(), &INT);
            assert_eq!(result.err(), Some(Failure::NullReceiver));
            // A class missing from the table is reported before the name is read.
            let result = resolve_field(&empty, &object(&c.node), core::ptr::null(), &INT);
            assert_eq!(result.err(), Some(Failure::UnknownClass));
        }
    }
}
