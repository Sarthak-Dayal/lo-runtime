//! Reflective construction uses the ordinary new path after runtime validation.

use crate::ast::Type;
use crate::ir::{
    reflect_metadata, CallTarget, FunctionIr, InstructionKind, IrType, Operand, Signature,
    Terminator, GENERATED_LINE,
};
use crate::symbols;
use crate::type_checker::{TypedConstructor, TypedExpr, TypedReflectField, TypedReflectInvoke};

use super::{byte_length, value_type, Builder, Context};

/// getfield and setfield helpers, indexed by the requested type's IR kind:
/// Int32, Bool, then Ref (String or class).
pub(super) const GETFIELD_HELPERS: [&str; 3] = [
    "lo_reflect_getfield_int",
    "lo_reflect_getfield_bool",
    "lo_reflect_getfield_ref",
];
pub(super) const SETFIELD_HELPERS: [&str; 3] = [
    "lo_reflect_setfield_int",
    "lo_reflect_setfield_bool",
    "lo_reflect_setfield_ref",
];

fn field_helper(helpers: [&'static str; 3], target: &Type) -> Result<&'static str, String> {
    let [int, bool, reference] = helpers;
    match value_type(target)? {
        IrType::Int32 => Ok(int),
        IrType::Bool => Ok(bool),
        IrType::Ref => Ok(reference),
        other => Err(format!("IR: field access cannot request {other:?}")),
    }
}

pub(super) fn lower_construct(
    ctx: &mut Context<'_>,
    class: &str,
    ctor: &TypedConstructor,
) -> Result<FunctionIr, String> {
    let formals = match ctor {
        TypedConstructor::Explicit { formals, .. } => formals,
        TypedConstructor::Implicit { fields } => fields,
    };
    let symbol = ctx.symbol(&symbols::construct(class, formals.len()))?;
    let mut builder = Builder::new(ctx, symbol, false, formals, &[], GENERATED_LINE)?;
    let actuals = builder
        .function
        .params
        .iter()
        .copied()
        .map(Operand::Value)
        .collect();
    let object = builder.allocate(class, actuals, GENERATED_LINE)?;
    builder.finish(Terminator::Return(Some(object)), None);
    builder.complete(&Type::Class(class.into()), GENERATED_LINE, GENERATED_LINE)
}

impl Builder<'_, '_> {
    pub(super) fn reflect_info(
        &mut self,
        receiver: &TypedExpr,
        line: u32,
    ) -> Result<Operand, String> {
        let receiver = self.expression(receiver)?;
        let table = self.ctx.symbol(symbols::REFLECTION_CLASSES)?;
        // Validate before allocation. Only a static pointer survives this call,
        // so the ReflectInfo object does not keep its receiver alive.
        let meta = self.runtime_value(
            "lo_reflect_class",
            vec![Operand::Symbol(table), receiver],
            line,
        )?;
        let descriptor = self.ctx.symbol(&symbols::class_descriptor("ReflectInfo"))?;
        let info = self.runtime_value("lo_alloc", vec![Operand::Symbol(descriptor)], line)?;
        self.emit(
            InstructionKind::Store {
                base: info,
                offset: self.ctx.target.reflect_info_metadata() as i32,
                value: meta,
                ty: IrType::Ptr,
            },
            line,
        );
        Ok(info)
    }

    pub(super) fn reflect_query(
        &mut self,
        method: &crate::type_checker::TypedMethodDecl,
    ) -> Result<(), String> {
        // Ordinary dispatch already checked the ReflectInfo receiver for null.
        // The runtime reads static metadata only, even when producing a String.
        let meta = self.load(
            self.receiver(),
            self.ctx.target.reflect_info_metadata() as i32,
            IrType::Ptr,
            method.line,
        );
        let mut args = vec![meta];
        args.extend(
            self.function
                .params
                .iter()
                .skip(1)
                .copied()
                .map(Operand::Value),
        );
        let result = self.runtime_value(
            &format!("lo_reflect_{}", method.method_name),
            args,
            method.line,
        )?;
        self.finish(Terminator::Return(Some(result)), None);
        Ok(())
    }

    pub(super) fn reflect_construct(
        &mut self,
        class: &str,
        name: &TypedExpr,
        actuals: Option<&[TypedExpr]>,
        line: u32,
    ) -> Result<Operand, String> {
        let name = self.expression(name)?;
        let table = self.ctx.symbol(symbols::REFLECTION_CLASSES)?;
        let target = self.ctx.symbol(&symbols::class_descriptor(class))?;
        let lookup = vec![Operand::Symbol(table), name, Operand::Symbol(target)];
        let Some(actuals) = actuals else {
            return self.runtime_value("lo_reflect_allocate", lookup, line);
        };

        // Validation runs after every operand, even when the class name is bad.
        let values = self.actuals(actuals)?;
        let types: Vec<_> = actuals.iter().map(TypedExpr::ty).collect();
        let tags = reflect_metadata::argument_tags(&mut self.ctx.ir, &types)?;
        let mut lookup = lookup;
        lookup.extend([
            Operand::Symbol(tags),
            Operand::Int(byte_length(values.len())?),
        ]);
        let cell = self.runtime_value("lo_reflect_constructor", lookup, line)?;

        // A validated subtype, including null, has the same IR Ref representation
        // as its parameter. Primitive arguments require exact tag equality.
        let params = types
            .iter()
            .map(|ty| match ty {
                Some(ty) => value_type(ty),
                None => Ok(IrType::Ref),
            })
            .collect::<Result<_, _>>()?;
        let signature = self.ctx.ir.intern_signature(Signature {
            params,
            result: Some(IrType::Ref),
        });
        let code = self.load(cell, 0, IrType::CodePtr(signature), line);
        self.invoke(CallTarget::Indirect(code), signature, values, line)
            .ok_or_else(|| "IR: reflective constructor has no result".into())
    }

    /// Receiver, name and actuals, then validation, then an indirect call
    /// through the method record's code cell. The static tag array starts with
    /// the requested return type, followed by one tag per actual.
    pub(super) fn reflect_invoke(
        &mut self,
        invoke: &TypedReflectInvoke,
    ) -> Result<Option<Operand>, String> {
        let line = invoke.line;
        let receiver = self.expression(&invoke.receiver)?;
        let name = self.expression(&invoke.name)?;
        let values = self.actuals(&invoke.actuals)?;
        let types: Vec<_> = invoke.actuals.iter().map(TypedExpr::ty).collect();
        let mut tag_types = vec![Some(invoke.target.clone())];
        tag_types.extend(types.iter().cloned());
        let tags = reflect_metadata::argument_tags(&mut self.ctx.ir, &tag_types)?;
        let table = self.ctx.symbol(symbols::REFLECTION_CLASSES)?;
        let cell = self.runtime_value(
            "lo_reflect_method",
            vec![
                Operand::Symbol(table),
                receiver,
                name,
                Operand::Symbol(tags),
                Operand::Int(byte_length(values.len())?),
            ],
            line,
        )?;

        // Validation guarantees the method's return type equals the target and
        // each parameter has this actual's IR representation (see above).
        let mut params = vec![IrType::Ref];
        for ty in &types {
            params.push(match ty {
                Some(ty) => value_type(ty)?,
                None => IrType::Ref,
            });
        }
        let result = match &invoke.target {
            Type::Void => None,
            ty => Some(value_type(ty)?),
        };
        let signature = self.ctx.ir.intern_signature(Signature { params, result });
        let code = self.load(cell, 0, IrType::CodePtr(signature), line);
        let mut args = vec![receiver];
        args.extend(values);
        Ok(self.invoke(CallTarget::Indirect(code), signature, args, line))
    }

    /// Receiver, then name, then a call to the typed helper, which validates
    /// and reads. The requested type goes in a one-element static tag array.
    pub(super) fn reflect_getfield(
        &mut self,
        field: &TypedReflectField,
    ) -> Result<Operand, String> {
        let helper = field_helper(GETFIELD_HELPERS, &field.target)?;
        let receiver = self.expression(&field.receiver)?;
        let name = self.expression(&field.name)?;
        let args = self.field_arguments(&field.target, receiver, name)?;
        self.runtime_value(helper, args, field.line)
    }

    /// Receiver, name and value, then a call to the typed helper, which
    /// validates, checks the value's class and writes through the barrier.
    pub(super) fn reflect_setfield(
        &mut self,
        field: &TypedReflectField,
        value: &TypedExpr,
    ) -> Result<(), String> {
        let helper = field_helper(SETFIELD_HELPERS, &field.target)?;
        let receiver = self.expression(&field.receiver)?;
        let name = self.expression(&field.name)?;
        let value = self.expression(value)?;
        let mut args = self.field_arguments(&field.target, receiver, name)?;
        args.push(value);
        self.runtime(helper, args, field.line)?;
        Ok(())
    }

    fn field_arguments(
        &mut self,
        target: &Type,
        receiver: Operand,
        name: Operand,
    ) -> Result<Vec<Operand>, String> {
        let tags = reflect_metadata::argument_tags(&mut self.ctx.ir, &[Some(target.clone())])?;
        let table = self.ctx.symbol(symbols::REFLECTION_CLASSES)?;
        Ok(vec![
            Operand::Symbol(table),
            receiver,
            name,
            Operand::Symbol(tags),
        ])
    }
}
