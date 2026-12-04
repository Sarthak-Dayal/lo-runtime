//! Reflective construction uses the ordinary new path after runtime validation.

use crate::ast::Type;
use crate::ir::{
    reflect_metadata, CallTarget, FunctionIr, IrType, Operand, Signature, Terminator,
    GENERATED_LINE,
};
use crate::symbols;
use crate::type_checker::{TypedConstructor, TypedExpr};

use super::{byte_length, value_type, Builder, Context};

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
}
