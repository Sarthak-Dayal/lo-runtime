//! Builder helpers for operations that touch memory or call out: variable reads
//! and writes, field stores (through the write barrier), allocation, null
//! checks, virtual dispatch, method calls, I/O wrappers and String operators.

use crate::ast::{Binop, IoOp};
use crate::type_checker::{
    BindingInfo, MethodResolution, TypedExpr, TypedMethodCall, TypedObjName,
};

use super::{binary_op, byte_length, value_type, Builder};
use crate::ir::*;
use crate::symbols;

impl Builder<'_, '_> {
    pub(super) fn load(&mut self, base: Operand, offset: i32, ty: IrType, line: u32) -> Operand {
        let dst = self.value(ty);
        self.emit(InstructionKind::Load { dst, base, offset }, line);
        Operand::Value(dst)
    }

    pub(super) fn call(
        &mut self,
        symbol: SymbolId,
        args: Vec<Operand>,
        line: u32,
    ) -> Option<Operand> {
        let sig = self.ctx.signature(symbol);
        self.invoke(CallTarget::Direct(symbol), sig, args, line)
    }

    pub(super) fn invoke(
        &mut self,
        target: CallTarget,
        signature: SignatureId,
        args: Vec<Operand>,
        line: u32,
    ) -> Option<Operand> {
        let dst = self.ctx.ir.signatures[signature.0]
            .result
            .map(|ty| self.value(ty));
        self.emit(InstructionKind::Call { dst, target, args }, line);
        dst.map(Operand::Value)
    }

    pub(super) fn runtime(
        &mut self,
        name: &str,
        args: Vec<Operand>,
        line: u32,
    ) -> Result<Option<Operand>, String> {
        let symbol = self.ctx.symbol(name)?;
        Ok(self.call(symbol, args, line))
    }

    pub(super) fn runtime_value(
        &mut self,
        name: &str,
        args: Vec<Operand>,
        line: u32,
    ) -> Result<Operand, String> {
        self.runtime(name, args, line)?
            .ok_or_else(|| format!("IR: {name} has no result"))
    }

    pub(super) fn read_binding(
        &mut self,
        name: &str,
        binding: &BindingInfo,
        line: u32,
    ) -> Result<Operand, String> {
        let ty = value_type(binding.ty())?;
        Ok(match binding {
            // No LO expression assigns, so a local's register cannot change
            // while the rest of the expression is evaluated; read it in place.
            BindingInfo::Local(_) | BindingInfo::Formal(_) => {
                Operand::Value(self.local(name, line)?)
            }
            BindingInfo::Field { owner, .. } => {
                let offset = self.ctx.field_offset(owner, name)?;
                self.load(self.receiver(), offset, ty, line)
            }
            BindingInfo::Prebound(_) => {
                let frame = self.ctx.symbol(symbols::BINDINGS)?;
                let offset = self.ctx.binding_offset(name)?;
                self.load(Operand::Symbol(frame), offset, IrType::Ref, line)
            }
        })
    }

    pub(super) fn assign(
        &mut self,
        name: &str,
        binding: &BindingInfo,
        value: Operand,
        line: u32,
    ) -> Result<(), String> {
        match binding {
            BindingInfo::Local(_) | BindingInfo::Formal(_) => {
                let dst = self.local(name, line)?;
                self.emit(InstructionKind::Copy { dst, src: value }, line);
            }
            BindingInfo::Field { owner, ty } => {
                let offset = self.ctx.field_offset(owner, name)?;
                self.store_field(self.receiver(), offset, value, value_type(ty)?, line)?;
            }
            BindingInfo::Prebound(_) => {
                return Err(format!(
                    "IR: assignment to pre-bound {name} passed type checking"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn store_binding(
        &mut self,
        name: &str,
        value: Operand,
        line: u32,
    ) -> Result<(), String> {
        let frame = self.ctx.symbol(symbols::BINDINGS)?;
        let offset = self.ctx.binding_offset(name)?;
        self.emit(
            InstructionKind::Store {
                base: Operand::Symbol(frame),
                offset,
                value,
                ty: IrType::Ref,
            },
            line,
        );
        Ok(())
    }

    pub(super) fn store_field(
        &mut self,
        object: Operand,
        offset: i32,
        value: Operand,
        ty: IrType,
        line: u32,
    ) -> Result<(), String> {
        // Every reference store goes through `lo_gc_write_barrier`, which performs
        // the store and lets a generational collector record it (runtime-abi
        // §3.4). The one exception is a pointer to static data (the empty
        // string), which the collector never moves or frees, so a plain store is
        // enough.
        let value_is_static = self.ctx.ir.is_static_ref(value);
        if ty == IrType::Ref && !value_is_static {
            self.runtime(
                "lo_gc_write_barrier",
                vec![object, Operand::Int(offset), value],
                line,
            )?;
        } else {
            self.emit(
                InstructionKind::Store {
                    base: object,
                    offset,
                    value,
                    ty,
                },
                line,
            );
        }
        Ok(())
    }

    pub(super) fn actuals(&mut self, actuals: &[TypedExpr]) -> Result<Vec<Operand>, String> {
        actuals.iter().map(|e| self.expression(e)).collect()
    }

    pub(super) fn allocate(
        &mut self,
        class: &str,
        actuals: Vec<Operand>,
        line: u32,
    ) -> Result<Operand, String> {
        let descriptor = self.ctx.symbol(&symbols::class_descriptor(class))?;
        let object = self.runtime_value("lo_alloc", vec![Operand::Symbol(descriptor)], line)?;
        let empty = Operand::Symbol(self.ctx.symbol(symbols::EMPTY_STRING)?);
        for offset in self.ctx.string_offsets(class)? {
            self.store_field(object, offset, empty, IrType::Ref, line)?;
        }
        let ctor = self
            .ctx
            .symbol(&symbols::constructor(class, actuals.len()))?;
        let mut args = vec![object];
        args.extend(actuals);
        self.call(ctor, args, line);
        Ok(object)
    }

    fn null_guard(&mut self, receiver: Operand, method: &str, line: u32) -> Result<(), String> {
        let condition = self.value(IrType::Bool);
        self.emit(
            InstructionKind::Binary {
                dst: condition,
                op: BinaryOp::Eq,
                lhs: receiver,
                rhs: Operand::Null,
            },
            line,
        );
        let abort = self.block();
        let next = self.block();
        self.finish(
            Terminator::Branch {
                condition: Operand::Value(condition),
                then_block: abort,
                else_block: next,
            },
            Some(line),
        );
        self.current = Some(abort);
        let bytes = self.ctx.bytes(method.as_bytes())?;
        let target = self.ctx.symbol("lo_abort_null_receiver")?;
        self.finish(
            Terminator::Abort {
                target,
                args: vec![
                    Operand::Symbol(bytes),
                    Operand::Int(byte_length(method.len())?),
                ],
            },
            Some(line),
        );
        self.current = Some(next);
        Ok(())
    }

    /// Virtual dispatch: `args[0]` is the receiver, whose descriptor's vtable
    /// holds `method` at the slot the type checker assigned.
    fn dispatch(
        &mut self,
        class: &str,
        method: &str,
        args: Vec<Operand>,
        line: u32,
    ) -> Result<Option<Operand>, String> {
        let info = self
            .ctx
            .classes
            .get(class)
            .ok_or("IR: missing dispatch class")?;
        let slot = *info
            .method_slot
            .get(method)
            .ok_or("IR: missing method slot")?;
        let entry = info
            .effective_methods
            .get(method)
            .ok_or("IR: missing effective method")?;
        let symbol = self.ctx.symbol(&symbols::method(&entry.owner, method))?;
        let signature = self.ctx.signature(symbol);
        // An object's first word is its class descriptor pointer (runtime-abi §2).
        let descriptor = self.load(args[0], 0, IrType::Ptr, line);
        let table = self.load(
            descriptor,
            self.ctx.target.descriptor().vtable as i32,
            IrType::Ptr,
            line,
        );
        let pointer = self.load(
            table,
            self.ctx.target.vtable_entry(slot) as i32,
            IrType::CodePtr(signature),
            line,
        );
        Ok(self.invoke(CallTarget::Indirect(pointer), signature, args, line))
    }

    /// Receiver, then actuals, then the null check (LO-3 §3.4.3), then the call.
    pub(super) fn method_call(
        &mut self,
        call: &TypedMethodCall,
    ) -> Result<Option<Operand>, String> {
        let receiver = match &call.obj_name {
            TypedObjName::This(..) | TypedObjName::Super(_) => self.receiver(),
            TypedObjName::Var {
                name,
                binding,
                line,
            } => self.read_binding(name, binding, *line)?,
            TypedObjName::Computed(expr, _) => self.expression(expr)?,
        };
        let mut args = vec![receiver];
        args.extend(self.actuals(&call.actuals)?);
        // `this` is never null, and `super.m()` runs on `this` (LO-3 §3.4.3).
        if !matches!(
            call.obj_name,
            TypedObjName::This(..) | TypedObjName::Super(_)
        ) {
            self.null_guard(receiver, &call.method_name, call.line)?;
        }
        let declaring_class = match &call.resolution {
            MethodResolution::Virtual { static_class } => {
                return self.dispatch(static_class, &call.method_name, args, call.line);
            }
            MethodResolution::Super { declaring_class } => declaring_class.as_str(),
            MethodResolution::Io { op } if is_input(op) => "Input",
            MethodResolution::Io { .. } => "Output",
        };
        let symbol = self
            .ctx
            .symbol(&symbols::method(declaring_class, &call.method_name))?;
        Ok(self.call(symbol, args, call.line))
    }

    pub(super) fn io_wrapper(&mut self, op: &IoOp, line: u32) -> Result<(), String> {
        let name = match op {
            IoOp::ReadInt => "lo_read_int",
            IoOp::ReadBool => "lo_read_bool",
            IoOp::ReadString => "lo_read_string",
            IoOp::Eof => "lo_eof",
            IoOp::PrintInt => "lo_print_int",
            IoOp::PrintBool => "lo_print_bool",
            IoOp::PrintString => "lo_print_string",
            IoOp::Println => "lo_println",
        };
        // Skip the receiver; output functions take the Output object's
        // destination (stdout/stderr) as a last argument.
        let mut args: Vec<_> = self
            .function
            .params
            .iter()
            .skip(1)
            .copied()
            .map(Operand::Value)
            .collect();
        if !is_input(op) {
            let destination = self.ctx.output_destination()?;
            args.push(self.load(self.receiver(), destination, IrType::Int32, line));
        }
        let result = self.runtime(name, args, line)?;
        self.finish(Terminator::Return(result), Some(line));
        Ok(())
    }

    pub(super) fn string_binary(
        &mut self,
        op: Binop,
        lhs: Operand,
        rhs: Operand,
        line: u32,
    ) -> Result<Operand, String> {
        let name = match op {
            Binop::Add => "lo_string_concat",
            Binop::Mul => "lo_string_repeat",
            Binop::Eq | Binop::Lt | Binop::Gt => "lo_string_compare",
            _ => return Err(format!("IR line {line}: unsupported String operator")),
        };
        let result = self.runtime_value(name, vec![lhs, rhs], line)?;
        if matches!(op, Binop::Eq | Binop::Lt | Binop::Gt) {
            // lo_string_compare returns <0, 0 or >0, so "a op b" becomes
            // "compare(a, b) op 0".
            let dst = self.value(IrType::Bool);
            self.emit(
                InstructionKind::Binary {
                    dst,
                    op: binary_op(op),
                    lhs: result,
                    rhs: Operand::Int(0),
                },
                line,
            );
            Ok(Operand::Value(dst))
        } else {
            Ok(result)
        }
    }
}

fn is_input(op: &IoOp) -> bool {
    matches!(
        op,
        IoOp::ReadInt | IoOp::ReadBool | IoOp::ReadString | IoOp::Eof
    )
}
