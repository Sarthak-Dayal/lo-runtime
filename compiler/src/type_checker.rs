// Four passes: declarations, inheritance, entry point, then bodies.

mod bodies;
mod class_table;
mod declarations;
mod entry_point;
mod errors;
mod inheritance;
mod reflect_info;
mod typed_ast;

pub use class_table::{ClassInfo, ClassTable, ConstructorSig, FieldInfo, MethodEntry, MethodSig};
pub use errors::{ErrorCode, TypeError};
pub use typed_ast::{
    BindingInfo, CastDirection, ClassKind, MethodResolution, ReflectionUses, TypedClassDecl,
    TypedConstructor, TypedDelegation, TypedExpr, TypedMethodBody, TypedMethodCall,
    TypedMethodDecl, TypedObjName, TypedProgram, TypedReflectField, TypedReflectInvoke, TypedStmt,
    TypedVar,
};

use crate::ast::Program;
use bodies::check_bodies;
use declarations::{gather_declarations, reject_reserved_class_names};
use entry_point::check_entry_point;
use inheritance::resolve_inheritance;

pub fn check_program(program: Program) -> Result<(TypedProgram, ClassTable), TypeError> {
    reject_reserved_class_names(&program)?;
    let mut program = crate::add_io_classes::add_io_classes(program);
    reflect_info::inject(&mut program);
    let mut table = gather_declarations(&program)?;
    resolve_inheritance(&mut table)?;
    check_entry_point(&table)?;
    let typed = check_bodies(&program, &table)?;
    Ok((typed, table))
}
