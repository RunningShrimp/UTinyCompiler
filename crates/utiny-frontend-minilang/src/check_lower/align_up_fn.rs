use super::*;

pub(super) fn align_up(offset: u64, align: u64) -> u64 {
    let a = align.max(1);
    let rem = offset % a;
    if rem == 0 { offset } else { offset + (a - rem) }
}

pub(super) fn resolve_local_struct(
    env: &mut ModuleEnv<'_>,
    sidx: usize,
    decls: &BTreeMap<usize, (String, StructDecl)>,
    state: &mut BTreeMap<usize, u8>,
) -> bool {
    match state.get(&sidx).copied().unwrap_or(0) {
        2 => return env.structs[sidx].ir_id.is_some(),
        1 => return false,
        _ => {}
    }
    state.insert(sidx, 1);
    let Some((file, sd)) = decls.get(&sidx).cloned() else {
        state.insert(sidx, 2);
        return env.structs[sidx].ir_id.is_some();
    };

    let mut seen_fields = BTreeSet::new();
    let mut fields = Vec::with_capacity(sd.fields.len());
    let mut ir_fields = Vec::with_capacity(sd.fields.len());
    let mut offset = 0u64;
    let mut max_align = 1u64;
    let mut layout_ok = true;

    for f in &sd.fields {
        if !seen_fields.insert(f.name.clone()) {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-TYPE-FIELD",
                "type_check",
                format!("duplicate field `{}` in struct `{}`", f.name, sd.name),
                SourceSpan {
                    file: file.clone(),
                    start: f.name_span.start,
                    end: f.name_span.end,
                },
                "give each struct field a unique name",
            );
            diag.anchor = Some(format!("struct:{}/field:{}:dup", sd.name, f.name));
            env.push_diag(*diag);
            layout_ok = false;
            continue;
        }
        let fty = env.resolve_type_ref(
            &file,
            &f.ty,
            &format!("struct:{}/field:{}", sd.name, f.name),
        );
        if let MiniType::Struct(target_sidx) = fty {
            if decls.contains_key(&target_sidx) {
                let target_state = state.get(&target_sidx).copied().unwrap_or(0);
                if target_state == 1 {
                    let mut diag = Diagnostic::user_source_with_span(
                        "E-MINILANG-TYPE-FIELD",
                        "type_check",
                        format!(
                            "recursive by-value struct field `{}` in struct `{}` forms a cycle",
                            f.name, sd.name
                        ),
                        SourceSpan {
                            file: file.clone(),
                            start: f.span.start,
                            end: f.span.end,
                        },
                        "break the recursive struct cycle so structs have finite size",
                    );
                    diag.anchor = Some(format!("struct:{}/cycle:{}", sd.name, f.name));
                    env.push_diag(*diag);
                    layout_ok = false;
                    fields.push(StructFieldInfo {
                        name: f.name.clone(),
                        ty: MiniType::Error,
                    });
                    continue;
                }
                if !resolve_local_struct(env, target_sidx, decls, state) {
                    layout_ok = false;
                }
            }
        }
        fields.push(StructFieldInfo {
            name: f.name.clone(),
            ty: fty,
        });
        if let Some(ir_ty) = env.ir_type(fty) {
            let fsize = env.table.size_of(ir_ty).unwrap_or(0);
            let falign = env.table.align_of(ir_ty).unwrap_or(1).max(1);
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset = offset.saturating_add(fsize);
            max_align = max_align.max(falign);
            ir_fields.push(StructFieldDef {
                name: f.name.clone(),
                ty: ir_ty,
                byte_offset,
                bitfield: None,
                embedded: false,
            });
        } else {
            layout_ok = false;
        }
    }

    let size = align_up(offset, max_align);
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = Diagnostic::user_source_with_span(
            "E-MINILANG-TYPE-FIELD",
            "type_check",
            format!("struct `{}` exceeds 64 KiB by-value size limit", sd.name),
            SourceSpan {
                file: file.clone(),
                start: sd.name_span.start,
                end: sd.name_span.end,
            },
            "reduce the size of struct fields",
        );
        diag.anchor = Some(format!("struct:{}/size", sd.name));
        env.push_diag(*diag);
        layout_ok = false;
    }

    env.structs[sidx].fields = fields;
    if layout_ok {
        let nominal_name = if sd.is_pub {
            format!("{}::{}", env.module_id, sd.name)
        } else {
            format!("{}::{PRIV_STRUCT_MARKER}{}", env.module_id, sd.name)
        };
        let layout_key: Vec<(&str, u64)> = ir_fields
            .iter()
            .map(|f| (f.name.as_str(), f.byte_offset))
            .collect();
        let def_digest = digest_bytes(
            format!("{MINILANG_PROFILE}:{nominal_name}:{size}:{max_align}:false:{layout_key:?}")
                .as_bytes(),
        );
        let ir_id = env.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: MINILANG_PROFILE.to_owned(),
                file,
                name: nominal_name,
                def_digest,
            },
            fields: ir_fields,
            size,
            align: max_align,
            has_flex_array: false,
        });
        env.structs[sidx].ir_id = Some(ir_id);
    }

    state.insert(sidx, 2);
    env.structs[sidx].ir_id.is_some()
}

pub(super) struct FnLowerer<'a, 'b> {
    pub(super) env: &'a mut ModuleEnv<'b>,
    pub(super) file: &'a str,
    pub(super) fn_name: String,
    pub(super) caller_canonical: String,
    pub(super) ret_ty: MiniType,
    pub(super) scopes: Vec<BTreeMap<String, LocalVar>>,
    pub(super) next_slot: usize,
    pub(super) blocks: Vec<BlockIrV2>,
    pub(super) cur: usize,
    pub(super) terminated: bool,
    pub(super) emit_ir: bool,
    pub(super) call_counter: usize,
    pub(super) op_counter: usize,
    pub(super) ret_counter: usize,
}

impl<'a, 'b> FnLowerer<'a, 'b> {
    pub(super) fn span(&self, r: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: r.start,
            end: r.end,
        }
    }

    pub(super) fn alloc_slot(&mut self, range: &Range<usize>, ty: MiniType) -> Option<usize> {
        let slot = self.next_slot;
        if let Err(diag) = utiny_frontend_spi::local_slot_limit(self.file, range.clone(), slot) {
            self.env.push_diag(*diag);
            self.emit_ir = false;
            return None;
        }
        self.next_slot += 1;
        if let Some(ir_ty) = self.env.ir_type(ty) {
            self.push_inst(InstructionV2::Local(slot, ir_ty));
        }
        Some(slot)
    }

    pub(super) fn push_inst(&mut self, inst: InstructionV2) {
        if self.emit_ir && !self.terminated {
            self.blocks[self.cur].instructions.push(inst);
        }
    }

    pub(super) fn finish_block(&mut self, term: TerminatorV2) {
        if self.emit_ir && !self.terminated {
            self.blocks[self.cur].terminator = term;
            self.terminated = true;
        }
    }

    pub(super) fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    pub(super) fn switch_to(&mut self, blk: usize) {
        self.cur = blk;
        self.terminated = false;
    }

    pub(super) fn lookup_var(&self, name: &str) -> Option<&LocalVar> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    pub(super) fn lookup_var_mut(&mut self, name: &str) -> Option<&mut LocalVar> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                return Some(v);
            }
        }
        None
    }
}
