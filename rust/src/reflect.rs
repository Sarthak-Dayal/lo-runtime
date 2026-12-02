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

#[repr(C)]
pub(crate) struct ClassTable {
    count: u32,
    reserved: u32,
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
    reserved: u32,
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

enum Failure {
    UnknownClass,
    UnknownMethod,
    TypeMismatch,
    ArityMismatch,
    ArgumentTypeMismatch,
}

#[cold]
fn abort(failure: Failure) -> ! {
    let msg = match failure {
        Failure::UnknownClass => "lo_reflect: unknown class",
        Failure::UnknownMethod => "lo_reflect: unknown method",
        Failure::TypeMismatch => "lo_reflect: type mismatch",
        Failure::ArityMismatch => "lo_reflect: arity mismatch",
        Failure::ArgumentTypeMismatch => "lo_reflect: argument type mismatch",
    };
    runtime_abort(msg, EXIT_REFLECT)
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

unsafe fn class_entries(table: *const ClassTable) -> &'static [ClassEntry] {
    let entries = table
        .byte_add(offset_of!(ClassTable, entries))
        .cast::<ClassEntry>();
    records(entries, (*table).count)
}

unsafe fn resolve_class(
    table: *const ClassTable,
    name: *const Object,
    wanted: *const ClassDescriptor,
) -> &'static ClassMeta {
    let name = string_ops::bytes(name);
    let entry = class_entries(table)
        .iter()
        .find(|entry| {
            let descriptor = &*entry.descriptor;
            name == records(descriptor.name, descriptor.name_len)
        })
        .unwrap_or_else(|| abort(Failure::UnknownClass));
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
    let ctor = records(meta.ctors, meta.ctor_count)
        .iter()
        .find(|ctor| ctor.arity == argc)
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
        runtime_abort("lo_reflect: null receiver", EXIT_NULL_DISPATCH);
    }
    let class = (*receiver).class_descriptor;
    let meta = &*class_entries(table)
        .iter()
        .find(|entry| core::ptr::eq(entry.descriptor, class))
        .unwrap_or_else(|| abort(Failure::UnknownMethod))
        .meta;
    let name = string_ops::bytes(name);
    let method = records(meta.methods, meta.method_count)
        .iter()
        .find(|method| name == records(method.name, method.name_len))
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
    class_entries(table)
        .iter()
        .find(|entry| core::ptr::eq(entry.descriptor, (*receiver).class_descriptor))
        .map(|entry| entry.meta)
        .unwrap_or_else(|| abort(Failure::UnknownClass))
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
