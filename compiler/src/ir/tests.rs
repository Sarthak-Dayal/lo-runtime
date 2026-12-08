use super::*;

fn copy(value: i32) -> Instruction {
    Instruction {
        kind: InstructionKind::Copy {
            dst: VirtualRegId(0),
            src: Operand::Int(value),
        },
        line: 1,
    }
}
fn example() -> ProgramIr {
    let mut program = ProgramIr {
        debug_info: None,
        data: vec![],
        startup: None,
        symbols: vec![Symbol {
            name: "example".into(),
            kind: SymbolKind::Function(SignatureId(0)),
        }],
        signatures: vec![Signature {
            params: vec![],
            result: Some(IrType::Int32),
        }],
        functions: vec![FunctionIr {
            symbol: SymbolId(0),
            params: vec![],
            register_types: vec![],
            register_names: vec![],
            root_slots: 0,
            debug_root_homes: Default::default(),
            entry: BlockId(0),
            decl_line: 1,
            end_line: 1,
            blocks: vec![
                BasicBlock {
                    instructions: vec![],
                    terminator: Terminator::Branch {
                        condition: Operand::Bool(true),
                        then_block: BlockId(1),
                        else_block: BlockId(2),
                    },
                    terminator_line: None,
                },
                BasicBlock {
                    instructions: vec![copy(1)],
                    terminator: Terminator::Jump(BlockId(3)),
                    terminator_line: None,
                },
                BasicBlock {
                    instructions: vec![copy(2)],
                    terminator: Terminator::Jump(BlockId(3)),
                    terminator_line: None,
                },
                BasicBlock {
                    instructions: vec![],
                    terminator: Terminator::Return(Some(Operand::Value(VirtualRegId(0)))),
                    terminator_line: None,
                },
            ],
        }],
    };
    program.functions[0].new_register(IrType::Int32, Some("result".into()));
    program
}

#[test]
fn new_register_keeps_types_and_names_aligned() {
    let mut program = example();
    let function = &mut program.functions[0];
    let object = function.new_register(IrType::Ref, Some("object".into()));
    let pointer = function.new_register(IrType::Ptr, None);
    assert_eq!(object, VirtualRegId(1));
    assert_eq!(pointer, VirtualRegId(2));
    assert_eq!(
        function.register_types,
        vec![IrType::Int32, IrType::Ref, IrType::Ptr]
    );
    assert_eq!(
        function.register_names,
        vec![Some("result".into()), Some("object".into()), None]
    );
    program.validate().unwrap();
}

#[test]
fn use_def_helpers_preserve_order_and_duplicate_reads() {
    let register = VirtualRegId(0);
    let binary = InstructionKind::Binary {
        dst: register,
        op: BinaryOp::Add,
        lhs: Operand::Value(register),
        rhs: Operand::Value(register),
    };
    assert_eq!(binary.destination(), Some(register));
    assert_eq!(binary.used_registers(), vec![register, register]);

    let pointer = VirtualRegId(1);
    let call = InstructionKind::Call {
        dst: Some(VirtualRegId(2)),
        target: CallTarget::Indirect(Operand::Value(pointer)),
        args: vec![
            Operand::Value(register),
            Operand::Int(7),
            Operand::Value(register),
        ],
    };
    assert_eq!(call.used_registers(), vec![register, register, pointer]);
    let abort = Terminator::Abort {
        target: SymbolId(0),
        args: vec![
            Operand::Value(register),
            Operand::Null,
            Operand::Value(register),
        ],
    };
    assert_eq!(abort.used_registers(), vec![register, register]);
}

#[test]
fn dump_preserves_external_data_and_function_layout() {
    let mut program = example();
    let receiver = program.functions[0].new_register(IrType::Ref, Some("receiver".into()));
    let condition = program.functions[0].new_register(IrType::Bool, None);
    program.functions[0].params = vec![receiver, condition];
    program.signatures[0].params = vec![IrType::Ref, IrType::Bool];
    program.functions[0].root_slots = 2;
    program.startup = Some(SymbolId(0));
    let runtime_signature = program.intern_signature(Signature {
        params: vec![IrType::Int32, IrType::Ptr],
        result: None,
    });
    program.symbols.extend([
        Symbol {
            name: "runtime".into(),
            kind: SymbolKind::Function(runtime_signature),
        },
        Symbol {
            name: "external_data".into(),
            kind: SymbolKind::Data,
        },
        Symbol {
            name: "empty_ref".into(),
            kind: SymbolKind::StaticRef,
        },
        Symbol {
            name: "constants".into(),
            kind: SymbolKind::Data,
        },
        Symbol {
            name: "globals".into(),
            kind: SymbolKind::Data,
        },
    ]);
    program.data = vec![
        DataDef {
            symbol: SymbolId(4),
            section: Section::ReadOnly,
            align: 4,
            items: vec![
                DataItem::Bytes(vec![0, 15, 255]),
                DataItem::Bytes(vec![]),
                DataItem::Addr(SymbolId(0)),
            ],
        },
        DataDef {
            symbol: SymbolId(5),
            section: Section::Writable,
            align: 8,
            items: vec![DataItem::U32(42), DataItem::Zero(8)],
        },
    ];
    program.validate().unwrap();
    assert_eq!(
        program.dump(),
        concat!(
            "extern func @runtime(Int32, Ptr) -> Void\n",
            "extern data @external_data\n",
            "extern ref @empty_ref\n",
            ".rodata @constants align 4 {\n",
            "  bytes \"\\x00\\x0f\\xff\"\n",
            "  bytes \"\"\n",
            "  addr @example\n",
            "}\n",
            ".data @globals align 8 {\n",
            "  u32 42\n",
            "  zero 8\n",
            "}\n",
            "\nfunc @example(receiver:Ref, t2:Bool) -> Int32 entry .L0 roots 2 startup {\n",
            ".L0:\n",
            "  cbr true, .L1, .L2\n",
            ".L1:\n",
            "  result:Int32 = 1 ; line 1\n",
            "  br .L3\n",
            ".L2:\n",
            "  result:Int32 = 2 ; line 1\n",
            "  br .L3\n",
            ".L3:\n",
            "  ret result\n",
            "}\n",
        )
    );
}

#[test]
fn dump_preserves_duplicate_names_and_malformed_register_fallbacks() {
    let mut program = example();
    program.functions[0].register_names[0] = Some("shared".into());
    program.functions[0].new_register(IrType::Int32, Some("shared".into()));
    program.functions[0].new_register(IrType::Int32, Some("t7".into()));
    program.functions[0].new_register(IrType::Int32, Some("t+8".into()));
    program.functions[0].new_register(IrType::Int32, Some("ordinary".into()));
    program.functions[0].params = (0..5).map(VirtualRegId).collect();
    assert!(program.dump().contains(
        "func @example(shared.v0:Int32, shared.v1:Int32, t7.v2:Int32, t+8.v3:Int32, ordinary:Int32)"
    ));

    // Names beyond the type table still affect duplicate-name detection.
    program.functions[0].register_types.truncate(1);
    assert!(program
        .dump()
        .contains("shared.v0:Int32, shared.v1:<invalid type>"));
    program.functions[0].register_names.clear();
    program.functions[0].params = vec![VirtualRegId(99)];
    assert!(program.dump().contains("func @example(t99:<invalid type>)"));
    assert!(program.dump().contains("t0:Int32 = 1"));
}

#[test]
fn dump_preserves_invalid_function_and_signature_markers() {
    let mut program = example();
    program.symbols[0].kind = SymbolKind::Function(SignatureId(99));
    assert!(program
        .dump()
        .contains("func @example() -> <invalid signature>"));
    program.functions[0].symbol = SymbolId(99);
    let dump = program.dump();
    assert!(dump.contains("extern func @example<invalid signature:99>"));
    assert!(dump.contains("func @<invalid:99>() -> <invalid function>"));

    program.functions[0].symbol = SymbolId(0);
    program.symbols[0].kind = SymbolKind::Data;
    assert!(program
        .dump()
        .contains("func @example() -> <invalid function>"));
    program.symbols[0].kind = SymbolKind::Function(SignatureId(0));
    program.signatures[0] = Signature {
        params: vec![IrType::CodePtr(SignatureId(0))],
        result: Some(IrType::CodePtr(SignatureId(0))),
    };
    program.functions[0].new_register(IrType::CodePtr(SignatureId(0)), None);
    program.functions[0].params = vec![VirtualRegId(1)];
    assert!(program
        .dump()
        .contains("t1:CodePtr(<invalid nested CodePtr>) -> <invalid nested CodePtr>"));
}

#[test]
fn mutable_merge_and_readable_dump() {
    let p = example();
    p.validate().unwrap();
    assert_eq!(p.dump(), "\nfunc @example() -> Int32 entry .L0 roots 0 {\n.L0:\n  cbr true, .L1, .L2\n.L1:\n  result:Int32 = 1 ; line 1\n  br .L3\n.L2:\n  result:Int32 = 2 ; line 1\n  br .L3\n.L3:\n  ret result\n}\n");
}

#[test]
fn rejects_uninitialized_merge_and_loop() {
    let mut p = example();
    p.functions[0].blocks[2].instructions.clear();
    assert!(p.validate().unwrap_err().contains("used before assignment"));
    // A definition on a back edge cannot initialize the first iteration.
    p.functions[0].blocks[2].terminator = Terminator::Jump(BlockId(0));
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Copy {
            dst: VirtualRegId(0),
            src: Operand::Value(VirtualRegId(0)),
        },
        line: 1,
    });
    assert!(p.validate().unwrap_err().contains("used before assignment"));
}

#[test]
fn accepts_initialized_loop() {
    let mut p = example();
    p.functions[0].blocks[0].instructions.push(copy(0));
    p.functions[0].blocks[1].instructions = vec![Instruction {
        kind: InstructionKind::Binary {
            dst: VirtualRegId(0),
            op: BinaryOp::Add,
            lhs: Operand::Value(VirtualRegId(0)),
            rhs: Operand::Int(1),
        },
        line: 2,
    }];
    p.functions[0].blocks[1].terminator = Terminator::Branch {
        condition: Operand::Bool(false),
        then_block: BlockId(1),
        else_block: BlockId(3),
    };
    liveness::remove_dead_copies(&mut p.functions[0], DebugMode::Off);
    assert_eq!(p.functions[0].blocks[0].instructions.len(), 1);
    p.validate().unwrap();
}

#[test]
fn assignment_analysis_handles_reverse_block_order_and_unreachable_predecessors() {
    let mut program = example();
    program.functions[0].entry = BlockId(3);
    program.functions[0].blocks = vec![
        BasicBlock {
            instructions: vec![],
            terminator: Terminator::Return(Some(Operand::Value(VirtualRegId(0)))),
            terminator_line: None,
        },
        // This unreachable path does not initialize v0 and must not affect b0.
        BasicBlock {
            instructions: vec![],
            terminator: Terminator::Jump(BlockId(0)),
            terminator_line: None,
        },
        BasicBlock {
            instructions: vec![copy(7)],
            terminator: Terminator::Jump(BlockId(0)),
            terminator_line: None,
        },
        BasicBlock {
            instructions: vec![],
            terminator: Terminator::Jump(BlockId(2)),
            terminator_line: None,
        },
    ];
    program.validate().unwrap();

    // Assignment information must propagate through multiple iterations even
    // when blocks are visited in the reverse of execution order.
    program.functions[0].blocks[2].instructions.clear();
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: v0 used before assignment"
    );

    // Unreachable blocks still require valid IDs before assignment analysis.
    program.functions[0].blocks[1].terminator = Terminator::Jump(BlockId(99));
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b1: invalid target b99"
    );
}

#[test]
fn invalid_entry_parameter_and_destination_ids_return_errors() {
    let mut program = example();
    program.functions[0].blocks.clear();
    assert_eq!(
        program.validate().unwrap_err(),
        "example: invalid entry block"
    );

    let mut program = example();
    program.signatures[0].params = vec![IrType::Int32];
    program.functions[0].params = vec![VirtualRegId(99)];
    assert_eq!(
        program.validate().unwrap_err(),
        "example: unknown value v99"
    );

    let mut program = example();
    program.functions[0].blocks[0]
        .instructions
        .push(Instruction {
            kind: InstructionKind::Copy {
                dst: VirtualRegId(99),
                src: Operand::Int(1),
            },
            line: 42,
        });
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: line 42: unknown value v99"
    );
}

#[test]
fn verifier_errors_include_locations_and_expected_types() {
    let mut program = example();
    if let Terminator::Branch { condition, .. } = &mut program.functions[0].blocks[0].terminator {
        *condition = Operand::Int(1);
    }
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: expected Bool, got Int32"
    );

    program.functions[0].blocks[0].terminator = Terminator::Return(None);
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: return type mismatch: expected Some(Int32), got None"
    );

    let mut program = example();
    program.functions[0].blocks[0]
        .instructions
        .push(Instruction {
            kind: InstructionKind::Copy {
                dst: VirtualRegId(0),
                src: Operand::Value(VirtualRegId(0)),
            },
            line: 42,
        });
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: line 42: v0 used before assignment"
    );
}

#[test]
fn call_and_abort_errors_identify_argument_types_and_counts() {
    let mut program = example();
    program.signatures.push(Signature {
        params: vec![IrType::Ref, IrType::Int32],
        result: None,
    });
    program.symbols.push(Symbol {
        name: "helper".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    program.functions[0].blocks[0]
        .instructions
        .push(Instruction {
            kind: InstructionKind::Call {
                dst: None,
                target: CallTarget::Direct(SymbolId(1)),
                args: vec![Operand::Null, Operand::Bool(true)],
            },
            line: 42,
        });
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: line 42: call argument 2: expected Int32, got Bool"
    );
    if let InstructionKind::Call { args, .. } =
        &mut program.functions[0].blocks[0].instructions[0].kind
    {
        args.pop();
    }
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: line 42: call argument count mismatch: expected 2, got 1"
    );

    program.functions[0].blocks[0].instructions.clear();
    program.functions[0].blocks[0].terminator = Terminator::Abort {
        target: SymbolId(1),
        args: vec![Operand::Null, Operand::Bool(true)],
    };
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: abort argument 2: expected Int32, got Bool"
    );
    if let Terminator::Abort { args, .. } = &mut program.functions[0].blocks[0].terminator {
        args.pop();
    }
    assert_eq!(
        program.validate().unwrap_err(),
        "example: b0: abort argument count mismatch: expected 2, got 1"
    );
}

#[test]
fn rejects_invalid_targets_ids_and_types() {
    let mut p = example();
    p.functions[0].blocks[0].terminator = Terminator::Jump(BlockId(99));
    assert!(p.validate().unwrap_err().contains("invalid target"));
    p.functions[0].blocks[0].terminator =
        Terminator::Return(Some(Operand::Value(VirtualRegId(99))));
    assert!(p.validate().unwrap_err().contains("unknown value"));
    p.functions[0].blocks[0].terminator = Terminator::Return(Some(Operand::Bool(true)));
    assert!(p.validate().unwrap_err().contains("return type"));
}

#[test]
fn indirect_calls_check_signature_and_initialization() {
    let mut p = example();
    p.symbols.push(Symbol {
        name: "callee".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    p.signatures.push(Signature {
        params: vec![IrType::Ref],
        result: Some(IrType::Int32),
    });
    p.functions[0].new_register(IrType::CodePtr(SignatureId(1)), None);
    p.functions[0].blocks[0].instructions = vec![
        Instruction {
            kind: InstructionKind::Copy {
                dst: VirtualRegId(1),
                src: Operand::Symbol(SymbolId(1)),
            },
            line: 1,
        },
        Instruction {
            kind: InstructionKind::Call {
                dst: Some(VirtualRegId(0)),
                target: CallTarget::Indirect(Operand::Value(VirtualRegId(1))),

                args: vec![Operand::Null],
            },
            line: 2,
        },
    ];
    p.validate().unwrap();
    assert!(p.dump().contains("call_indirect t1(null)"));
    if let InstructionKind::Call { args, .. } = &mut p.functions[0].blocks[0].instructions[1].kind {
        args.clear();
    }
    assert!(p.validate().unwrap_err().contains("argument count"));
}

#[test]
fn reference_store_requires_barrier_call() {
    let mut p = example();
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Store {
            base: Operand::Null,
            offset: 0,
            value: Operand::Null,
            ty: IrType::Ref,
        },
        line: 1,
    });
    assert!(p.validate().unwrap_err().contains("write-barrier call"));
    p.symbols.push(Symbol {
        name: "lo_gc_write_barrier".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    p.signatures.push(Signature {
        params: vec![IrType::Ref, IrType::Int32, IrType::Ref],
        result: None,
    });
    p.functions[0].blocks[0].instructions[0].kind = InstructionKind::Call {
        dst: None,
        target: CallTarget::Direct(SymbolId(1)),

        args: vec![Operand::Null, Operand::Int(0), Operand::Null],
    };
    p.validate().unwrap();
}

#[test]
fn static_objects_are_references_not_raw_data() {
    let mut p = example();
    p.symbols.push(Symbol {
        name: "LO_EMPTY_STRING".into(),
        kind: SymbolKind::StaticRef,
    });
    p.functions[0].new_register(IrType::Ref, None);
    p.functions[0].params.push(VirtualRegId(1));
    p.signatures[0].params.push(IrType::Ref);
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Store {
            base: Operand::Value(VirtualRegId(1)),
            offset: 0,
            value: Operand::Symbol(SymbolId(1)),
            ty: IrType::Ref,
        },
        line: 1,
    });
    p.symbols.push(Symbol {
        name: "consume_string".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    p.signatures.push(Signature {
        params: vec![IrType::Ref],
        result: None,
    });
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Call {
            dst: None,
            target: CallTarget::Direct(SymbolId(2)),

            args: vec![Operand::Symbol(SymbolId(1))],
        },
        line: 1,
    });
    p.validate().unwrap();
    p.symbols[1].kind = SymbolKind::Data;
    assert!(p.validate().is_err());
    p.functions[0].blocks[0].instructions.remove(0);
    assert!(p.validate().unwrap_err().contains("expected Ref, got Ptr"));
}

#[test]
fn abort_is_a_checked_terminal_call() {
    let mut p = example();
    p.symbols.push(Symbol {
        name: "lo_abort_null_receiver".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    p.symbols.push(Symbol {
        name: "method_name".into(),
        kind: SymbolKind::Data,
    });
    p.signatures.push(Signature {
        params: vec![IrType::Ptr, IrType::Int32],
        result: None,
    });
    p.functions[0].blocks[0].terminator = Terminator::Abort {
        target: SymbolId(1),
        args: vec![Operand::Symbol(SymbolId(2)), Operand::Int(4)],
    };
    p.validate().unwrap();
    assert!(p.functions[0].blocks[0].terminator.successors().is_empty());
    assert!(p
        .dump()
        .contains("abort @lo_abort_null_receiver(@method_name, 4)"));
    if let Terminator::Abort { args, .. } = &mut p.functions[0].blocks[0].terminator {
        args[1] = Operand::Value(VirtualRegId(0));
    }
    assert!(p.validate().unwrap_err().contains("used before assignment"));
    p.functions[0].blocks[0].instructions.push(copy(4));
    p.validate().unwrap();
    p.signatures[1].result = Some(IrType::Int32);
    assert!(p.validate().unwrap_err().contains("must not return"));
    p.signatures[1].result = None;
    if let Terminator::Abort { args, .. } = &mut p.functions[0].blocks[0].terminator {
        args.pop();
    }
    assert!(p.validate().unwrap_err().contains("argument count"));
}

#[test]
fn checked_ir_must_be_unwrapped_before_editing() {
    let checked = example().verify().ok().unwrap();
    assert!(checked.program().dump().contains("func @example"));
    let mut program = checked.into_program();
    program.functions[0].entry = BlockId(99);
    assert!(program.verify().err().unwrap().contains("invalid entry"));
}

fn indirect_example() -> ProgramIr {
    let mut p = example();
    p.functions[0].new_register(IrType::CodePtr(SignatureId(0)), None);
    p.functions[0].blocks[0].instructions = vec![
        Instruction {
            kind: InstructionKind::Copy {
                dst: VirtualRegId(1),
                src: Operand::Symbol(SymbolId(0)),
            },
            line: 1,
        },
        Instruction {
            kind: InstructionKind::Call {
                dst: Some(VirtualRegId(0)),
                target: CallTarget::Indirect(Operand::Value(VirtualRegId(1))),
                args: vec![],
            },
            line: 2,
        },
    ];
    p
}

#[test]
fn signatures_are_interned_and_calls_use_pointer_types() {
    let mut p = indirect_example();
    assert_eq!(p.intern_signature(p.signatures[0].clone()), SignatureId(0));
    assert_eq!(p.signatures.len(), 1);
    p.validate().unwrap();
    if let InstructionKind::Call { args, .. } = &mut p.functions[0].blocks[0].instructions[1].kind {
        args.push(Operand::Null);
    }
    assert!(p.validate().unwrap_err().contains("argument count"));
    let other = p.intern_signature(Signature {
        params: vec![IrType::Ref],
        result: Some(IrType::Int32),
    });
    p.functions[0].register_types[1] = IrType::CodePtr(other);
    assert!(p.validate().unwrap_err().contains("line 1"));
}

#[test]
fn vtable_data_and_load_preserve_declared_signature() {
    let mut p = indirect_example();
    p.symbols.push(Symbol {
        name: "example_vtable".into(),
        kind: SymbolKind::Data,
    });
    p.data.push(DataDef {
        symbol: SymbolId(1),
        section: Section::ReadOnly,
        align: 8,
        items: vec![DataItem::Addr(SymbolId(0))],
    });
    p.functions[0].blocks[0].instructions[0].kind = InstructionKind::Load {
        dst: VirtualRegId(1),
        base: Operand::Symbol(SymbolId(1)),
        offset: 0,
    };
    p.validate().unwrap();
    let dump = p.dump();
    assert!(dump.contains(".rodata @example_vtable align 8"));
    assert!(dump.contains("addr @example"));
    assert!(dump.contains("t1:CodePtr() -> Int32 = load [@example_vtable + 0]"));
    assert!(dump.contains("result:Int32 = call_indirect t1()"));
    let other = p.intern_signature(Signature {
        params: vec![],
        result: Some(IrType::Bool),
    });
    p.functions[0].register_types[1] = IrType::CodePtr(other);
    assert!(p.validate().unwrap_err().contains("result type"));
}

#[test]
fn invalid_and_nested_signatures_are_rejected() {
    let mut p = indirect_example();
    p.functions[0].register_types[1] = IrType::CodePtr(SignatureId(99));
    assert!(p.validate().unwrap_err().contains("unknown signature"));
    p.functions[0].register_types[1] = IrType::CodePtr(SignatureId(0));
    p.signatures.push(p.signatures[0].clone());
    assert!(p.validate().unwrap_err().contains("duplicate signature"));
    p.signatures[1].result = Some(IrType::CodePtr(SignatureId(1)));
    assert!(p.validate().unwrap_err().contains("cannot take or return"));
    assert!(p.dump().contains("func @example"));
}

#[test]
fn root_instructions_check_slots_and_types() {
    let mut p = example();
    p.functions[0].root_slots = 1;
    let object = p.functions[0].new_register(IrType::Ref, Some("object".into()));
    p.functions[0].blocks[0].instructions = vec![
        Instruction {
            kind: InstructionKind::RootStore {
                slot: 0,
                value: Operand::Null,
            },
            line: 1,
        },
        Instruction {
            kind: InstructionKind::RootLoad {
                dst: object,
                slot: 0,
            },
            line: 2,
        },
    ];
    p.validate().unwrap();
    assert!(p.dump().contains("object:Ref = root_load root0"));
    p.functions[0].root_slots = 0;
    assert!(p.validate().unwrap_err().contains("root slot"));
    p.functions[0].root_slots = 1;
    p.functions[0].blocks[0].instructions[0].kind = InstructionKind::RootStore {
        slot: 0,
        value: Operand::Int(1),
    };
    assert!(p.validate().unwrap_err().contains("expected Ref"));
    p.functions[0].blocks[0].instructions.remove(0);
    p.functions[0].register_types[object.0] = IrType::Int32;
    assert!(p.validate().unwrap_err().contains("expected Ref"));
}

#[test]
fn data_definitions_and_relocations_are_checked() {
    let mut p = example();
    p.symbols.push(Symbol {
        name: "globals".into(),
        kind: SymbolKind::Data,
    });
    p.data.push(DataDef {
        symbol: SymbolId(1),
        section: Section::Writable,
        align: 8,
        items: vec![
            DataItem::U32(1),
            DataItem::Bytes(vec![0x61, 0]),
            DataItem::Zero(4),
            DataItem::Addr(SymbolId(0)),
        ],
    });
    p.validate().unwrap();
    let dump = p.dump();
    assert!(dump.contains(".data @globals align 8"));
    assert!(dump.contains("u32 1\n  bytes \"a\\x00\"\n  zero 4\n  addr @example"));
    p.data[0].align = 3;
    assert!(p.validate().unwrap_err().contains("alignment"));
    p.data[0].align = 8;
    p.data[0].items.push(DataItem::Addr(SymbolId(99)));
    assert!(p.validate().unwrap_err().contains("unknown symbol"));
    p.data[0].items.pop();
    p.data.push(DataDef {
        symbol: SymbolId(1),
        section: Section::Writable,
        align: 8,
        items: vec![],
    });
    assert!(p.validate().unwrap_err().contains("duplicate data"));
}

#[test]
fn division_literals_require_special_case_lowering() {
    for op in [BinaryOp::Div, BinaryOp::Mod] {
        for divisor in [0, -1, 2] {
            let mut p = example();
            p.functions[0].blocks[0].instructions.push(Instruction {
                kind: InstructionKind::Binary {
                    dst: VirtualRegId(0),
                    op,
                    lhs: Operand::Int(i32::MIN),
                    rhs: Operand::Int(divisor),
                },
                line: 1,
            });
            assert_eq!(p.validate().is_ok(), divisor == 2);
        }
    }
}

#[test]
fn public_use_def_helpers_include_calls_and_terminators() {
    let call = InstructionKind::Call {
        dst: Some(VirtualRegId(0)),
        target: CallTarget::Indirect(Operand::Value(VirtualRegId(1))),
        args: vec![Operand::Value(VirtualRegId(2))],
    };
    assert_eq!(call.destination(), Some(VirtualRegId(0)));
    assert_eq!(call.operands().len(), 2);
    assert!(matches!(
        call.operands()[1],
        Operand::Value(VirtualRegId(1))
    ));
    assert_eq!(
        call.used_registers(),
        vec![VirtualRegId(2), VirtualRegId(1)]
    );
    let abort = Terminator::Abort {
        target: SymbolId(0),
        args: vec![Operand::Value(VirtualRegId(2))],
    };
    assert!(matches!(
        abort.operands()[0],
        Operand::Value(VirtualRegId(2))
    ));
    assert_eq!(abort.used_registers(), vec![VirtualRegId(2)]);
    assert!(InstructionKind::Copy {
        dst: VirtualRegId(0),
        src: Operand::Int(42),
    }
    .used_registers()
    .is_empty());
    assert!(Terminator::Return(Some(Operand::Int(42)))
        .used_registers()
        .is_empty());
    assert!(Terminator::Jump(BlockId(0)).operands().is_empty());
    assert!(matches!(
        Terminator::Return(Some(Operand::Value(VirtualRegId(0)))).operands()[0],
        Operand::Value(VirtualRegId(0))
    ));
    assert!(InstructionKind::RootLoad {
        dst: VirtualRegId(0),
        slot: 0
    }
    .operands()
    .is_empty());
}

#[test]
fn dump_uses_named_typed_calls_and_handles_invalid_ids() {
    let mut p = example();
    let signature = p.intern_signature(Signature {
        params: vec![IrType::Ptr],
        result: Some(IrType::Ref),
    });
    p.symbols.push(Symbol {
        name: "lo_alloc".into(),
        kind: SymbolKind::Function(signature),
    });
    p.symbols.push(Symbol {
        name: "lo_class_6_circle".into(),
        kind: SymbolKind::Data,
    });
    p.functions[0].new_register(IrType::Ref, None);
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Call {
            dst: Some(VirtualRegId(1)),
            target: CallTarget::Direct(SymbolId(1)),
            args: vec![Operand::Symbol(SymbolId(2))],
        },
        line: 1,
    });
    p.validate().unwrap();
    let dump = p.dump();
    assert!(dump.contains("t1:Ref = call @lo_alloc(@lo_class_6_circle)"));
    assert!(!dump.contains("may_gc"));
    assert!(!dump.contains("SignatureId"));
    p.functions[0].blocks[0].terminator = Terminator::Return(Some(Operand::Symbol(SymbolId(99))));
    assert!(p.validate().is_err());
    assert!(p.dump().contains("@<invalid:99>"));
}

#[test]
fn null_check_is_a_branch_to_an_abort_block() {
    let mut p = example();
    let abort_sig = p.intern_signature(Signature {
        params: vec![IrType::Ptr, IrType::Int32],
        result: None,
    });
    p.symbols.push(Symbol {
        name: "lo_abort_null_receiver".into(),
        kind: SymbolKind::Function(abort_sig),
    });
    p.symbols.push(Symbol {
        name: "method_name".into(),
        kind: SymbolKind::Data,
    });
    p.data.push(DataDef {
        symbol: SymbolId(2),
        section: Section::ReadOnly,
        align: 1,
        items: vec![DataItem::Bytes(b"draw".to_vec())],
    });
    p.signatures[0].params.push(IrType::Ref);
    p.functions[0].params.push(VirtualRegId(1));
    p.functions[0].new_register(IrType::Ref, Some("receiver".into()));
    p.functions[0].new_register(IrType::Bool, None);
    p.functions[0].blocks = vec![
        BasicBlock {
            instructions: vec![Instruction {
                kind: InstructionKind::Binary {
                    dst: VirtualRegId(2),
                    op: BinaryOp::Eq,
                    lhs: Operand::Value(VirtualRegId(1)),
                    rhs: Operand::Null,
                },
                line: 1,
            }],
            terminator: Terminator::Branch {
                condition: Operand::Value(VirtualRegId(2)),
                then_block: BlockId(1),
                else_block: BlockId(2),
            },
            terminator_line: None,
        },
        BasicBlock {
            instructions: vec![],
            terminator: Terminator::Abort {
                target: SymbolId(1),
                args: vec![Operand::Symbol(SymbolId(2)), Operand::Int(4)],
            },
            terminator_line: None,
        },
        BasicBlock {
            instructions: vec![],
            terminator: Terminator::Return(Some(Operand::Int(0))),
            terminator_line: None,
        },
    ];
    p.validate().unwrap();
    let dump = p.dump();
    assert!(dump.contains("t2:Bool = receiver == null"));
    assert!(dump.contains("cbr t2, .L1, .L2"));
    assert!(dump.contains("abort @lo_abort_null_receiver(@method_name, 4)"));
}

#[test]
fn names_are_unambiguous_and_malformed_ir_can_be_dumped() {
    let mut p = example();
    p.functions[0].register_names[0] = Some("t1".into());
    p.functions[0].new_register(IrType::Int32, None);
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Copy {
            dst: VirtualRegId(1),
            src: Operand::Int(7),
        },
        line: 1,
    });
    p.validate().unwrap();
    assert!(p.dump().contains("t1.v0:Int32 = 1"));
    assert!(p.dump().contains("t1:Int32 = 7"));
    p.functions[0].register_names.clear();
    assert!(p.validate().unwrap_err().contains("register_names"));
    assert!(p.dump().contains("t0:Int32 = 1"));
    p.signatures.push(Signature {
        params: vec![],
        result: Some(IrType::CodePtr(SignatureId(1))),
    });
    p.symbols.push(Symbol {
        name: "invalid".into(),
        kind: SymbolKind::Function(SignatureId(1)),
    });
    assert!(p.dump().contains("<invalid nested CodePtr>"));
}

#[test]
fn root_stores_read_initialized_values() {
    let mut p = example();
    p.functions[0].root_slots = 1;
    p.functions[0].new_register(IrType::Ref, None);
    p.functions[0].blocks[0].instructions.push(Instruction {
        kind: InstructionKind::RootStore {
            slot: 0,
            value: Operand::Value(VirtualRegId(1)),
        },
        line: 1,
    });
    assert!(p.validate().unwrap_err().contains("used before assignment"));
    p.functions[0].blocks[0].instructions.insert(
        0,
        Instruction {
            kind: InstructionKind::Copy {
                dst: VirtualRegId(1),
                src: Operand::Null,
            },
            line: 1,
        },
    );
    p.validate().unwrap();
}

#[test]
fn dead_defaults_are_removed_but_defaults_read_on_a_branch_survive() {
    let mut program = example();
    let function = &mut program.functions[0];
    function.blocks[0].instructions.push(copy(0));
    liveness::remove_dead_copies(function, DebugMode::Off);
    assert!(function.blocks[0].instructions.is_empty());
    assert_eq!(function.blocks[1].instructions.len(), 1);
    assert_eq!(function.blocks[2].instructions.len(), 1);
    function.blocks[0].instructions.push(copy(0));
    function.blocks[2].instructions.clear();
    liveness::remove_dead_copies(function, DebugMode::Off);
    assert_eq!(function.blocks[0].instructions.len(), 1);
    program.validate().unwrap();
}

#[test]
fn dead_copy_removal_preserves_calls_with_unused_results() {
    let mut program = example();
    let function = &mut program.functions[0];
    function.blocks[0].instructions.push(Instruction {
        kind: InstructionKind::Call {
            dst: Some(VirtualRegId(0)),
            target: CallTarget::Direct(SymbolId(0)),
            args: vec![],
        },
        line: 1,
    });
    liveness::remove_dead_copies(function, DebugMode::Off);
    assert!(matches!(
        function.blocks[0].instructions[0].kind,
        InstructionKind::Call { .. }
    ));
}

fn lowered(source: &str, debug: DebugMode) -> ProgramIr {
    let tokens = crate::lexer::tokenize(source).expect("lexes");
    let program = crate::parser::parse_program(&tokens).expect("parses");
    let (typed, classes) = crate::type_checker::check_program(program).expect("type checks");
    lower::lower_program(&typed, &classes, crate::layout::NATIVE, debug)
        .expect("lowers")
        .into_program()
}

fn function<'p>(program: &'p ProgramIr, symbol: &str) -> &'p FunctionIr {
    program
        .functions
        .iter()
        .find(|f| program.symbols[f.symbol.0].name == symbol)
        .expect(symbol)
}

const TERMINATOR_LINES_SOURCE: &str = "class Main () {
    int main() { return 0; }
}
class T () {
    int f(bool a, bool b) {
        int r;
        r = 0;
        if (a) {
            r = 1;
        } else {
            r = 2;
        }
        while ((a | b)) {
            break;
        }
        return 1;
    }
    void g() {
        int k;
        k = 3;
    }
}
";

#[test]
fn terminators_carry_their_statement_lines_and_connecting_jumps_carry_none() {
    let program = lowered(TERMINATOR_LINES_SOURCE, DebugMode::Off);
    let f = function(&program, "lo_method_1_T_1_f");
    let ends: Vec<(&str, Option<u32>)> = f
        .blocks
        .iter()
        .map(|block| {
            let kind = match block.terminator {
                Terminator::Jump(_) => "jump",
                Terminator::Branch { .. } => "branch",
                Terminator::Return(_) => "return",
                Terminator::Abort { .. } => "abort",
            };
            (kind, block.terminator_line)
        })
        .collect();
    // if (a): line 8; the `|` and the while test: line 13; break: 14; return 1: 16.
    assert!(ends.contains(&("branch", Some(8))), "{ends:?}");
    assert!(ends.contains(&("branch", Some(13))), "{ends:?}");
    assert!(ends.contains(&("jump", Some(14))), "{ends:?}");
    assert!(ends.contains(&("return", Some(16))), "{ends:?}");
    // Every other jump only connects blocks: the if join, the jump into the loop
    // test, the `|`'s join and the loop's back edge.
    let jumps_with_lines = ends
        .iter()
        .filter(|(kind, line)| *kind == "jump" && line.is_some())
        .count();
    assert_eq!(
        jumps_with_lines, 1,
        "only `break` is a jump with a line: {ends:?}"
    );

    // The hidden return closing a void body has no line of its own; the
    // function records its closing brace for the line marks.
    let g = function(&program, "lo_method_1_T_1_g");
    let last = g.blocks.last().expect("g has blocks");
    assert!(matches!(last.terminator, Terminator::Return(None)));
    assert_eq!(last.terminator_line, None);
    assert_eq!(g.end_line, 21);
}

#[test]
fn debug_build_moves_local_zero_init_to_line_0() {
    let init_line = |debug| {
        let program = lowered(TERMINATOR_LINES_SOURCE, debug);
        let f = function(&program, "lo_method_1_T_1_f");
        let first = &f.blocks[f.entry.0].instructions[0];
        assert!(
            matches!(first.kind, InstructionKind::Copy { .. }),
            "zero-init of r"
        );
        first.line
    };
    assert_eq!(
        init_line(DebugMode::Off),
        5,
        "default build: the method's line"
    );
    assert_eq!(init_line(DebugMode::On), GENERATED_LINE);
}

#[test]
fn debug_build_keeps_copies_into_named_values() {
    let source = "class Main () {
    int main() {
        int x;
        int y;
        x = 5;
        y = 1;
        return y;
    }
}
";
    // Copies into x after cleanup: its zero-init and `x = 5`, both never read.
    let copies_into_x = |debug| {
        let mut program = lowered(source, debug);
        let main = program
            .functions
            .iter_mut()
            .find(|f| f.register_names.iter().any(|n| n.as_deref() == Some("x")))
            .expect("main");
        liveness::remove_dead_copies(main, debug);
        let x = main
            .register_names
            .iter()
            .position(|n| n.as_deref() == Some("x"))
            .expect("x");
        main.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .filter(|i| matches!(i.kind, InstructionKind::Copy { dst, .. } if dst.0 == x))
            .count()
    };
    assert_eq!(copies_into_x(DebugMode::Off), 0, "default build drops both");
    assert_eq!(
        copies_into_x(DebugMode::On),
        2,
        "-g keeps the zero-init and x = 5"
    );
}

#[test]
fn debug_build_gives_named_values_their_own_stack_slots() {
    use register_allocator::{
        allocate_registers, PhysicalLocation, SpillSlotId, TargetConstraints,
    };
    let source = "class Main () {
    int main() { return 0; }
}
class Calc () {
    int f(int a, int b) {
        int x;
        int y;
        x = (a + b);
        y = (x * a);
        return (x + y);
    }
}
";
    // Where each register of Calc.f ends up, the way the driver builds it.
    let allocate = |debug| {
        let tokens = crate::lexer::tokenize(source).expect("lexes");
        let program = crate::parser::parse_program(&tokens).expect("parses");
        let (typed, classes) = crate::type_checker::check_program(program).expect("type checks");
        let ir =
            lower::lower_program(&typed, &classes, crate::layout::NATIVE, debug).expect("lowers");
        let mut program = gc_roots::insert_gc_roots(ir, debug);
        for function in &mut program.functions {
            liveness::remove_dead_copies(function, debug);
        }
        let checked = program.verify().expect("verifies");
        let allocation = allocate_registers(&checked, &TargetConstraints::system_v(), debug);
        let f = function(checked.program(), "lo_method_4_Calc_1_f");
        let names = f.register_names.clone();
        let locations = allocation.function_allocations[&f.symbol]
            .register_locations
            .clone();
        (names, locations)
    };

    let (names, debug) = allocate(DebugMode::On);
    let named: Vec<_> = (0..names.len()).filter(|&n| names[n].is_some()).collect();
    assert_eq!(named.len(), 5, "this, a, b, x, y");
    for (slot, &register) in named.iter().enumerate() {
        assert_eq!(
            debug[&VirtualRegId(register)],
            PhysicalLocation::Spill(SpillSlotId(slot)),
            "{:?} has its own stack slot under -g",
            names[register]
        );
    }

    let (_, default) = allocate(DebugMode::Off);
    assert!(
        named.iter().any(|&register| matches!(
            default.get(&VirtualRegId(register)),
            Some(PhysicalLocation::Register(_))
        )),
        "the default build still keeps some named values in registers"
    );
}

/// Lowered, rooted, cleaned and verified IR, as the driver builds it.
fn checked_ir(source: &str, debug: DebugMode) -> CheckedIr {
    let tokens = crate::lexer::tokenize(source).expect("lexes");
    let program = crate::parser::parse_program(&tokens).expect("parses");
    let (typed, classes) = crate::type_checker::check_program(program).expect("type checks");
    let ir = lower::lower_program(&typed, &classes, crate::layout::NATIVE, debug).expect("lowers");
    let mut program = gc_roots::insert_gc_roots(ir, debug);
    for function in &mut program.functions {
        liveness::remove_dead_copies(function, debug);
    }
    program.verify().expect("verifies")
}

/// `c` is read only as the receiver of `c.run(7)`, so it is never live across a
/// call: the default build never roots it, and a collection during `c.run`
/// would leave its home slot pointing at the old object.
const NAMED_REFS_SOURCE: &str = "class Main () {
    int main() {
        Calc c;
        int n;
        c = new Calc();
        n = c.run(7);
        return n;
    }
}
class Calc () {
    int run(int x) { return x; }
}
";

#[test]
fn debug_build_uses_permanent_root_homes_without_call_site_copies() {
    use register_allocator::{allocate_registers, spill_all, PhysicalLocation, TargetConstraints};
    let ir = checked_ir(NAMED_REFS_SOURCE, DebugMode::On);
    let main = function(ir.program(), "lo_method_4_Main_4_main");
    let c = VirtualRegId(
        main.register_names
            .iter()
            .position(|n| n.as_deref() == Some("c"))
            .unwrap(),
    );
    let slot = main.debug_root_homes[&c];
    for allocation in [
        allocate_registers(&ir, &TargetConstraints::system_v(), DebugMode::On),
        spill_all::spill_everything_program(&ir),
    ] {
        assert_eq!(
            allocation.function_allocations[&main.symbol].register_locations[&c],
            PhysicalLocation::Root(slot)
        );
    }
    for instruction in main.blocks.iter().flat_map(|b| &b.instructions) {
        match instruction.kind {
            InstructionKind::RootStore { slot, .. } | InstructionKind::RootLoad { slot, .. } => {
                assert!(!main.debug_root_homes.values().any(|home| *home == slot));
            }
            _ => {}
        }
    }
    let leaf = function(ir.program(), "lo_method_4_Calc_3_run");
    assert!(leaf.debug_root_homes.is_empty());
    assert_eq!(leaf.root_slots, 0);
    let normal = checked_ir(NAMED_REFS_SOURCE, DebugMode::Off);
    assert!(normal
        .program()
        .functions
        .iter()
        .all(|f| f.debug_root_homes.is_empty()));
}

#[test]
fn verifier_rejects_invalid_debug_root_homes() {
    let make = || checked_ir(NAMED_REFS_SOURCE, DebugMode::On).into_program();
    let mut program = make();
    let main = program
        .functions
        .iter_mut()
        .find(|f| f.debug_root_homes.len() >= 2)
        .unwrap();
    let mut registers: Vec<_> = main.debug_root_homes.keys().copied().collect();
    registers.sort_by_key(|r| r.0);
    let slot = main.debug_root_homes[&registers[0]];
    main.debug_root_homes.insert(registers[1], slot);
    assert!(program.verify().err().unwrap().contains("distinct slots"));

    let mut program = make();
    let main = program
        .functions
        .iter_mut()
        .find(|f| !f.debug_root_homes.is_empty())
        .unwrap();
    let register = *main.debug_root_homes.keys().next().unwrap();
    main.debug_root_homes.insert(register, main.root_slots);
    assert!(program
        .verify()
        .err()
        .unwrap()
        .contains("invalid root slot"));

    let mut program = make();
    let main = program
        .functions
        .iter_mut()
        .find(|f| !f.debug_root_homes.is_empty())
        .unwrap();
    let slot = *main.debug_root_homes.values().next().unwrap();
    main.blocks[0].instructions.push(Instruction {
        kind: InstructionKind::RootStore {
            slot,
            value: Operand::Null,
        },
        line: 0,
    });
    assert!(program
        .verify()
        .err()
        .unwrap()
        .contains("explicit root traffic"));
}

#[test]
fn debug_build_gives_every_function_its_frame_info() {
    use register_allocator::{allocate_registers, TargetConstraints};
    let assembly = |debug| {
        let ir = checked_ir(NAMED_REFS_SOURCE, debug);
        let allocation = allocate_registers(&ir, &TargetConstraints::system_v(), debug);
        crate::codegen::emit_program(
            ir.program(),
            &allocation,
            debug,
            std::path::Path::new("test.lo"),
        )
        .expect("emits")
    };

    assert!(!assembly(DebugMode::Off).contains(".cfi"));

    let asm = assembly(DebugMode::On);
    let lines: Vec<&str> = asm.lines().map(str::trim).collect();
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i] == ".cfi_startproc")
        .collect();
    // Every function the program defines, plus the C `main` wrapper.
    let functions = asm
        .lines()
        .filter(|line| line.starts_with(".type ") && line.ends_with(", @function"))
        .count();
    assert_eq!(starts.len(), functions);
    assert_eq!(
        lines.iter().filter(|line| **line == ".cfi_endproc").count(),
        functions
    );
    for &start in &starts {
        assert_eq!(
            lines[start..start + 6],
            [
                ".cfi_startproc",
                "push rbp",
                ".cfi_def_cfa_offset 16",
                ".cfi_offset 6, -16",
                "mov rbp, rsp",
                ".cfi_def_cfa_register 6",
            ],
            "the three frame-info states follow {}",
            lines[start - 1]
        );
    }
}

const LINE_TABLE_SOURCE: &str = "class Main () {
    int main() {
        Calc c;
        c = new Calc();
        c.skip();
        return c.count(3);
    }
}
class Calc () {
    int count(int n) {
        while ((n > 0)) {
            n = (n - 1);
        }
        if ((n = 0)) {
            return 1;
        } else {
            return 0;
        }
    }
    void skip() {
        while (true) {
            break;
        }
    }
    void nest(int n) {
        while ((n > 0)) {
            while ((n > 5)) {
                n = (n - 1);
            }
            n = (n - 2); } }
    void spin(int n) { while ((n > 0)) {
            n = (n - 1);
        } }
    void pick(int n) {
        if ((n > 0)) { ; } else {
            n = 1;
        }
    }
}
";

/// Each function in `-g` assembly: its name, then the lines after its label up
/// to and including `.cfi_endproc`.
fn asm_functions(asm: &str) -> Vec<(String, Vec<String>)> {
    let mut functions: Vec<(String, Vec<String>)> = vec![];
    let mut in_function = false;
    for line in asm.lines() {
        let text = line.trim();
        if !line.starts_with(' ') && !line.starts_with('.') && text.ends_with(':') {
            functions.push((text.trim_end_matches(':').to_string(), vec![]));
            in_function = true;
        } else if in_function {
            functions.last_mut().unwrap().1.push(text.to_string());
            in_function = text != ".cfi_endproc";
        }
    }
    // Data labels (descriptors, strings) are not functions.
    functions.retain(|(_, lines)| lines.iter().any(|line| line == ".cfi_startproc"));
    functions
}

fn asm_function<'a>(functions: &'a [(String, Vec<String>)], name: &str) -> &'a [String] {
    &functions
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no function {name}"))
        .1
}

#[derive(Debug, PartialEq)]
struct Mark {
    line: u32,
    stopping_point: bool,
    prologue_end: bool,
}

/// The line marks in a function, in order.
fn line_marks(lines: &[String]) -> Vec<Mark> {
    lines
        .iter()
        .filter_map(|line| line.strip_prefix(".loc 1 "))
        .map(|mark| Mark {
            line: mark.split(' ').next().unwrap().parse().unwrap(),
            stopping_point: mark.contains("is_stmt 1"),
            prologue_end: mark.ends_with("prologue_end"),
        })
        .collect()
}

/// The last line mark before the first `ret` in a function.
fn return_mark(lines: &[String]) -> &str {
    let ret = lines.iter().position(|l| l == "ret").unwrap();
    lines[..ret]
        .iter()
        .rev()
        .find(|l| l.starts_with(".loc"))
        .unwrap()
}

fn line_table_asm(debug: DebugMode) -> String {
    use register_allocator::{allocate_registers, TargetConstraints};
    let ir = checked_ir(LINE_TABLE_SOURCE, debug);
    let allocation = allocate_registers(&ir, &TargetConstraints::system_v(), debug);
    let source = std::path::Path::new("test.lo");
    crate::codegen::emit_program(ir.program(), &allocation, debug, source).expect("emits")
}

/// `LINE_TABLE_SOURCE`'s methods and their declaration lines.
const DECLARED_METHODS: [(&str, u32); 6] = [
    ("lo_method_4_Main_4_main", 2),
    ("lo_method_4_Calc_5_count", 10),
    ("lo_method_4_Calc_4_skip", 20),
    ("lo_method_4_Calc_4_nest", 25),
    ("lo_method_4_Calc_4_spin", 31),
    ("lo_method_4_Calc_4_pick", 34),
];

fn is_declared(name: &str) -> bool {
    DECLARED_METHODS.iter().any(|(method, _)| *method == name)
}

#[test]
fn default_build_has_no_line_table() {
    let asm = line_table_asm(DebugMode::Off);
    assert!(!asm.contains(".loc") && !asm.contains(".file"));
}

#[test]
fn debug_build_names_the_source_file() {
    let asm = line_table_asm(DebugMode::On);
    assert!(asm.contains(".file 1 \"test.lo\"\n"));
    assert!(asm.contains(".section .debug_line,\"\",@progbits\n.Ldebug_line0:\n"));
}

#[test]
fn debug_build_emits_compiler_written_functions_first_without_marks() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    let first_declared = functions
        .iter()
        .position(|(name, _)| is_declared(name))
        .unwrap();
    assert!(functions[first_declared..]
        .iter()
        .all(|(name, _)| is_declared(name)));
    for (name, lines) in &functions[..first_declared] {
        assert!(line_marks(lines).is_empty(), "{name} has no line marks");
    }
}

#[test]
fn debug_build_starts_each_method_at_its_declaration_without_stopping() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    for (name, decl_line) in DECLARED_METHODS {
        let lines = asm_function(&functions, name);
        let entry = Mark {
            line: decl_line,
            stopping_point: false,
            prologue_end: false,
        };
        assert_eq!(
            line_marks(lines)[0],
            entry,
            "{name} starts at its declaration"
        );
        assert_eq!(
            lines[1], ".cfi_startproc",
            "{name}: the mark is before push rbp"
        );
    }
    // spin's loop test is on its declaration line, and is still that line's
    // stopping point.
    let spin = asm_function(&functions, "lo_method_4_Calc_4_spin");
    let loop_test = Mark {
        line: 31,
        stopping_point: true,
        prologue_end: false,
    };
    assert!(line_marks(spin).contains(&loop_test), "{spin:#?}");
}

#[test]
fn debug_build_has_one_prologue_end_per_method() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    for (name, _) in DECLARED_METHODS {
        let marks = line_marks(asm_function(&functions, name));
        let prologue_ends = marks.iter().filter(|mark| mark.prologue_end).count();
        assert_eq!(prologue_ends, 1, "{name}");
    }
}

#[test]
fn debug_build_has_one_stopping_point_per_line() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    for (name, _) in DECLARED_METHODS {
        let marks = line_marks(asm_function(&functions, name));
        let mut stopped = std::collections::HashSet::new();
        assert!(
            marks
                .iter()
                .filter(|mark| mark.stopping_point)
                .all(|mark| stopped.insert(mark.line)),
            "{name}: {marks:#?}"
        );
    }
}

#[test]
fn debug_build_ends_every_setup_block_in_a_prologue_end_jump() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    // The jump runs once per call, after all setup, whatever the first
    // statement is.
    for (name, _) in DECLARED_METHODS {
        let lines = asm_function(&functions, name);
        let prologue_end = lines
            .iter()
            .position(|l| l.ends_with("prologue_end"))
            .unwrap();
        assert!(
            lines[prologue_end + 1].starts_with("jmp "),
            "{name}: {lines:#?}"
        );
    }
    // count starts with a while: the jump names the loop's line, and the loop
    // test keeps line 11's stopping point.
    let count = asm_function(&functions, "lo_method_4_Calc_5_count");
    assert!(count.contains(&".loc 1 11 0 is_stmt 0 prologue_end".to_string()));
    let loop_test = Mark {
        line: 11,
        stopping_point: true,
        prologue_end: false,
    };
    assert!(line_marks(count).contains(&loop_test));
    // Main.main's local `c` gets its default (null) before `prologue_end`, so a
    // breakpoint on the method already sees `c = null`.
    let main = asm_function(&functions, "lo_method_4_Main_4_main");
    let pushed = main.iter().position(|l| l == "call lo_push_frame").unwrap();
    let prologue_end = main
        .iter()
        .position(|l| l.ends_with("prologue_end"))
        .unwrap();
    assert!(
        main[pushed + 1..prologue_end]
            .iter()
            .any(|l| l.ends_with(", 0")),
        "{main:#?}"
    );
}

#[test]
fn debug_build_puts_the_hidden_return_on_the_closing_brace_without_stopping() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    let skip = asm_function(&functions, "lo_method_4_Calc_4_skip");
    assert_eq!(return_mark(skip), ".loc 1 24 0 is_stmt 0", "{skip:#?}");
    // nest's closing brace shares line 30 with `n = (n - 2);`, inside the outer
    // loop. The return is laid out first (in the loop's exit block), but line
    // 30's stopping point stays on the assignment, which runs on every pass.
    let nest = asm_function(&functions, "lo_method_4_Calc_4_nest");
    assert_eq!(return_mark(nest), ".loc 1 30 0 is_stmt 0", "{nest:#?}");
    let line_30 = nest
        .iter()
        .position(|l| l == ".loc 1 30 0 is_stmt 1")
        .unwrap();
    let ret = nest.iter().position(|l| l == "ret").unwrap();
    assert!(line_30 > ret, "{nest:#?}");
    // pick's empty `then` branch jumps straight to the block holding only the
    // hidden return: that jump also names the closing brace, line 38.
    let pick = asm_function(&functions, "lo_method_4_Calc_4_pick");
    let into_return = pick
        .windows(2)
        .any(|pair| pair[0] == ".loc 1 38 0 is_stmt 0" && pair[1].starts_with("jmp "));
    assert!(into_return, "{pick:#?}");
}

#[test]
fn debug_build_keeps_a_break_jump_that_would_fall_through() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    // skip's `break` jumps to the loop exit, the next block: the jump stays so
    // line 22 has code to stop on.
    let skip = asm_function(&functions, "lo_method_4_Calc_4_skip");
    let break_mark = skip
        .iter()
        .position(|l| l.starts_with(".loc 1 22 "))
        .unwrap();
    assert!(skip[break_mark + 1].starts_with("jmp "), "{skip:#?}");
}

#[test]
fn debug_build_marks_a_jump_that_starts_its_block() {
    let functions = asm_functions(&line_table_asm(DebugMode::On));
    // An unmarked jump at the top of a block would map to whatever line
    // precedes it in the file.
    for (name, _) in DECLARED_METHODS {
        let lines = asm_function(&functions, name);
        for pair in lines.windows(2) {
            let starts_block = pair[0].starts_with(".L") && pair[0].ends_with(':');
            assert!(
                !(starts_block && pair[1].starts_with("jmp ")),
                "{name}: unmarked jump after {}",
                pair[0]
            );
        }
    }
}

#[test]
fn reflect_allocates_after_validation_and_stores_only_static_metadata() {
    let p = lowered("class Box () { int f() { return 1; } }
        class Main () { int main() { ReflectInfo r; r = reflect(new Box()); return r.method_count(); } }",
        DebugMode::Off);
    let main = function(&p, "lo_method_4_Main_4_main");
    let instructions: Vec<_> = main.blocks.iter().flat_map(|b| &b.instructions).collect();
    let lookup = instructions
        .iter()
        .position(|i| {
            matches!(i.kind,
        InstructionKind::Call { target: CallTarget::Direct(s), .. }
        if p.symbols[s.0].name == "lo_reflect_class")
        })
        .unwrap();
    assert!(matches!(instructions[lookup + 1].kind,
        InstructionKind::Call { target: CallTarget::Direct(s), .. }
        if p.symbols[s.0].name == "lo_alloc"));
    assert!(matches!(
        instructions[lookup + 2].kind,
        InstructionKind::Store {
            ty: IrType::Ptr,
            offset: 16,
            ..
        }
    ));
    // No invoke occurs, but introspection must still see Box.f.
    let methods = p.find_symbol("lo_reflect_class_3_Box_methods").unwrap();
    let data = p.data.iter().find(|d| d.symbol == methods).unwrap();
    assert_eq!(data.items.len(), 6); // One MethodMeta record.
    let expected = p.find_symbol("lo_method_3_Box_1_f").unwrap();
    assert_eq!(data.items.last(), Some(&DataItem::Addr(expected)));
}

#[test]
fn reflection_shares_identical_ordered_field_layouts() {
    let p = lowered(
        r#"class Link () { }
        class OtherLink () { }
        class First (String label; int count; Link next;) { }
        class Child extends First () [ Child() { super("", 0, null); } ] { }
        class Second (String label; int count; Link next;) { }
        class ChangedName (String title; int count; Link next;) { }
        class ChangedType (String label; bool count; Link next;) { }
        class ChangedReference (String label; int count; OtherLink next;) { }
        class ChangedOrder (int count; String label; Link next;) { }
        class Main () {
            int main() {
                ReflectInfo info;
                info = reflect(allocate(First, "First"));
                return info.field_count();
            }
        }"#,
        DebugMode::Off,
    );

    let field_array = |class: &str| {
        let name = format!("lo_reflect_class_{}_{class}", class.len());
        let id = p.find_symbol(&name).unwrap();
        let metadata = p.data.iter().find(|data| data.symbol == id).unwrap();
        match metadata.items[3] {
            DataItem::Addr(array) => array,
            ref other => panic!("{class} has no field array: {other:?}"),
        }
    };
    let first = field_array("First");
    assert_eq!(field_array("Child"), first);
    assert_eq!(field_array("Second"), first);
    for class in ["ChangedName", "ChangedType", "ChangedReference", "ChangedOrder"] {
        assert_ne!(field_array(class), first, "{class}");
    }
}

#[test]
fn reflect_info_helpers_do_not_leak_into_nonreflection_programs() {
    let plain = lowered("class Main () { int main() { return 0; } }", DebugMode::Off);
    assert!(!plain
        .symbols
        .iter()
        .any(|s| s.name.contains("ReflectInfo") || s.name.starts_with("lo_reflect_")));
    let typed_only = lowered(
        "class Main () { int main() { ReflectInfo r; r = null; return 0; } }",
        DebugMode::Off,
    );
    assert!(typed_only.find_symbol("lo_class_11_ReflectInfo").is_some());
    assert!(typed_only.find_symbol("lo_reflect_class_name").is_some());
    assert!(typed_only.find_symbol("lo_reflect_class").is_none());
}

#[test]
fn shared_reflection_arrays_preserve_overridden_method_targets() {
    let program = lowered(
        "class Base (int value;) { int f(int n) { return n; } }
        class Child extends Base () [ Child() { super(1); } ] { }
        class Edited extends Base () [ Edited() { super(1); } ] {
            int f(int n) { return (n + 1); }
        }
        class Main () { int main() {
            ReflectInfo info;
            info = reflect(new Base(1));
            return info.field_count();
        } }",
        DebugMode::Off,
    );
    let record = |name| {
        let symbol = program.find_symbol(name).unwrap();
        &program.data.iter().find(|data| data.symbol == symbol).unwrap().items
    };
    let base = record("lo_reflect_class_4_Base");
    let child = record("lo_reflect_class_5_Child");
    let edited = record("lo_reflect_class_6_Edited");
    assert!(matches!(base[3], DataItem::Addr(_)));
    assert_eq!(base[3], child[3]); // Fields.
    assert_eq!(base[3], edited[3]);
    assert!(matches!(base[4], DataItem::Addr(_)));
    assert_eq!(base[4], child[4]); // Methods.
    assert_ne!(base[4], edited[4]);
}

#[test]
fn invoke_only_omits_field_records() {
    let program = lowered(
        r#"class Box (String label;) { int f(int n) { return n; } }
        class Main () { int main() { return invoke(int, new Box("x"), "f", 1); } }"#,
        DebugMode::Off,
    );
    let symbol = program.find_symbol("lo_reflect_class_3_Box").unwrap();
    let metadata = program.data.iter().find(|data| data.symbol == symbol).unwrap();
    assert_eq!(metadata.items[1], DataItem::U32(0));
    assert_eq!(metadata.items[3], DataItem::Zero(crate::layout::NATIVE.ptr));
    assert!(matches!(metadata.items[4], DataItem::Addr(_)));
}

fn direct_calls(program: &ProgramIr, symbol: &str) -> Vec<String> {
    function(program, symbol)
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter_map(|i| match i.kind {
            InstructionKind::Call {
                target: CallTarget::Direct(s),
                ..
            } => Some(program.symbols[s.0].name.clone()),
            _ => None,
        })
        .filter(|name| name.starts_with("lo_reflect_"))
        .collect()
}

#[test]
fn getfield_and_setfield_lower_to_one_typed_helper_call_each() {
    let p = lowered(
        "class Node (int count; bool on; String label; Node next;) { }
        class Main () { int main() {
            Node o; int c; bool b; String s; Node n;
            o = new Node(1, true, \"x\", null);
            c = getfield(int, o, \"count\");
            b = getfield(bool, o, \"on\");
            s = getfield(String, o, \"label\");
            n = getfield(Node, o, \"next\");
            setfield(int, o, \"count\", 2);
            setfield(bool, o, \"on\", false);
            setfield(String, o, \"label\", \"y\");
            setfield(Node, o, \"next\", o);
            return c;
        } }",
        DebugMode::Off,
    );
    assert_eq!(
        direct_calls(&p, "lo_method_4_Main_4_main"),
        [
            "lo_reflect_getfield_int",
            "lo_reflect_getfield_bool",
            "lo_reflect_getfield_ref",
            "lo_reflect_getfield_ref",
            "lo_reflect_setfield_int",
            "lo_reflect_setfield_bool",
            "lo_reflect_setfield_ref",
            "lo_reflect_setfield_ref",
        ]
    );
}

#[test]
fn field_helpers_are_declared_only_for_the_forms_a_program_uses() {
    let get_only = lowered(
        "class Box (int count;) { }
        class Main () { int main() { return getfield(int, new Box(1), \"count\"); } }",
        DebugMode::Off,
    );
    assert!(get_only.find_symbol("lo_reflect_getfield_int").is_some());
    assert!(get_only.find_symbol("lo_reflect_setfield_int").is_none());
    let set_only = lowered(
        "class Box (int count;) { }
        class Main () { int main() { setfield(int, new Box(1), \"count\", 2); return 0; } }",
        DebugMode::Off,
    );
    assert!(set_only.find_symbol("lo_reflect_setfield_int").is_some());
    assert!(set_only.find_symbol("lo_reflect_getfield_int").is_none());
    let plain = lowered("class Main () { int main() { return 0; } }", DebugMode::Off);
    assert!(plain.find_symbol("lo_reflect_getfield_int").is_none());
}
