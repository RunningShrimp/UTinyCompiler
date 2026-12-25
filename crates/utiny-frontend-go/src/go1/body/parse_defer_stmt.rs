use super::*;

mod defer_target;

use defer_target::DeferTarget;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_defer_stmt(&mut self) -> Go1Result<()> {
        let defer_tok = self.cursor.tokens.next().expect("defer");
        let call = self.parse_expr(1)?;
        let span = defer_tok.span.start..call.span.end;
        if !self.emit_ir || self.current_block.is_none() {
            return Ok(());
        }
        let src = self.span(&span);
        let rb = self.ensure_recover_block(&span);

        let (target, eval_slots) = self.defer_target(&call, &span)?;

        // Build synthetic 0-param 0-result thunk function capturing pre-evaluated slots
        let thunk_ty = GoType::Func {
            params: Vec::new(),
            results: Vec::new(),
        };
        let thunk_ir = self.env.intern_ir(&thunk_ty);

        let (env_ptr_ty, thunk_params, mut thunk_insts) = if eval_slots.is_empty() {
            (None, Vec::new(), Vec::new())
        } else {
            let env_name = format!("__defer_env_{}", self.env.structs.len());
            let mut fields = Vec::with_capacity(eval_slots.len());
            let mut ir_fields = Vec::with_capacity(eval_slots.len());
            let mut offset = 0u64;
            let mut max_align = 1u64;
            for (idx, (_, ty)) in eval_slots.iter().enumerate() {
                let (fsz, fal) = self.env.size_and_align(ty).unwrap_or((8, 8));
                offset = align_up(offset, fal);
                let fir = self.env.intern_ir(ty);
                fields.push(GoStructField {
                    name: format!("a{idx}"),
                    ty: ty.clone(),
                    embedded: false,
                    byte_offset: offset,
                });
                ir_fields.push(StructFieldDef {
                    name: format!("a{idx}"),
                    ty: fir,
                    byte_offset: offset,
                    bitfield: None,
                    embedded: false,
                });
                offset += fsz;
                max_align = max_align.max(fal);
            }
            let size = align_up(offset, max_align);
            let def_digest = digest_bytes(format!("go1.denv:{env_name}:{ir_fields:?}").as_bytes());
            let env_ir = self.env.table.intern(TypeKind::Struct {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: self.cursor.file.to_owned(),
                    name: env_name.clone(),
                    def_digest: def_digest.clone(),
                },
                fields: ir_fields,
                size,
                align: max_align,
                has_flex_array: false,
                flex_member: None,
            });
            let sid = self.env.structs.len();
            self.env.structs.push(GoStructDef {
                name: env_name,
                file: self.cursor.file.to_owned(),
                span: span.clone(),
                fields,
                size,
                align: max_align,
                ir_id: env_ir,
                def_digest,
            });
            let env_struct_ty = GoType::Struct(sid);
            let ptr_ty = GoType::Pointer(Box::new(env_struct_ty));
            let ptr_ir = self.env.intern_ir(&ptr_ty);

            // Allocate & initialize env struct on heap in outer frame
            let env_slot = self.new_local(&ptr_ty, span.clone())?;
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: src.clone(),
            });
            self.emit(InstructionV2::StoreLocal(env_slot));
            self.emit(InstructionV2::LoadLocal(env_slot));
            for (slot, _) in &eval_slots {
                self.emit(InstructionV2::LoadLocal(*slot));
            }
            self.emit(InstructionV2::MakeStruct { ty: env_ir });
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: src.clone(),
            });
            self.emit(InstructionV2::LoadLocal(env_slot));

            // Inside thunk: load all captured values from env ptr (local 0)
            let mut insts = Vec::new();
            for (idx, (_, ty)) in eval_slots.iter().enumerate() {
                let fptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let fptr_ir = self.env.intern_ir(&fptr_ty);
                insts.push(InstructionV2::LoadLocal(0));
                insts.push(InstructionV2::FieldPtr {
                    ptr_ty: ptr_ir,
                    field_idx: idx,
                    out_ptr_ty: fptr_ir,
                });
                insts.push(InstructionV2::LoadPtrAt {
                    ptr_ty: fptr_ir,
                    volatile: false,
                    atomic: false,
                    source: src.clone(),
                });
            }
            (Some(ptr_ir), vec![ptr_ir], insts)
        };

        let drop_cnt = match target {
            DeferTarget::Direct {
                function,
                result_count,
            } => {
                thunk_insts.push(InstructionV2::CallDirect { function });
                result_count
            }
            DeferTarget::Indirect {
                callee_ty,
                result_count,
            } => {
                let fir = self.env.intern_ir(&callee_ty);
                thunk_insts.push(InstructionV2::CallIndirectAt {
                    func_ty: fir,
                    source: src.clone(),
                });
                result_count
            }
            DeferTarget::Interface {
                iface_ty,
                method_idx,
                result_count,
            } => {
                let iir = self.env.intern_ir(&iface_ty);
                thunk_insts.push(InstructionV2::CallInterfaceAt {
                    iface_ty: iir,
                    method_idx,
                    source: src.clone(),
                });
                result_count
            }
        };
        for _ in 0..drop_cnt {
            thunk_insts.push(InstructionV2::Drop);
        }
        let thunk_name = format!("__defer_thunk_{}", self.env.extra_functions.len());
        let thunk_fn_idx = self.env.alloc_extra_fn(FunctionIrV2 {
            name: thunk_name,
            params: thunk_params,
            results: Vec::new(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: thunk_insts,
                terminator: TerminatorV2::Return { count: 0 },
            }],
        });
        self.emit(InstructionV2::MakeClosure {
            func_ty: thunk_ir,
            function: thunk_fn_idx,
            env_ptr_ty,
        });
        self.emit(InstructionV2::DeferPush {
            func_ty: thunk_ir,
            recover_block: rb,
        });
        Ok(())
    }
}
