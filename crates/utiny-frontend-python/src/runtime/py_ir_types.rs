use super::*;

impl PyIrTypes {
    pub fn new(table: &mut TypeTable) -> Self {
        let unit = table.unit_id();
        let bool_ty = table.bool_id();
        let u8_ty = table.u8_id();
        let i32_ty = table.i32_id();
        let u32_ty = table.u32_id();
        let i64_ty = table.i64_id();
        let f64_ty = table.f64_id();
        let complex128_ty = table.complex128_id();
        let string_ty = table.string_id();
        let dyn_ty = table.intern(TypeKind::DynValue);
        let ptr_dyn_ty = table.intern(TypeKind::Pointer {
            target: dyn_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let u8_slice_ty = table.intern(TypeKind::Slice { elem: u8_ty });
        let fn_plain_ty = table.intern(TypeKind::Func {
            params: vec![dyn_ty, dyn_ty],
            results: vec![dyn_ty],
            is_closure: false,
        });
        let fn_closure_ty = table.intern(TypeKind::Func {
            params: vec![dyn_ty, dyn_ty],
            results: vec![dyn_ty],
            is_closure: true,
        });
        let fn_gen_step_ty = fn_plain_ty;
        let exc_packet_ty = table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "py3/0.1".to_owned(),
                file: "<runtime>".to_owned(),
                name: "py_exc_packet".to_owned(),
                def_digest: "py3.exc_packet.v1".to_owned(),
            },
            fields: vec![
                StructFieldDef {
                    name: "exc".to_owned(),
                    ty: dyn_ty,
                    byte_offset: 0,
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "display".to_owned(),
                    ty: string_ty,
                    byte_offset: 8,
                    bitfield: None,
                    embedded: false,
                },
            ],
            size: 24,
            align: 8,
            has_flex_array: false,
            flex_member: None,
        });
        Self {
            unit,
            bool_ty,
            u8_ty,
            i32_ty,
            u32_ty,
            i64_ty,
            f64_ty,
            complex128_ty,
            string_ty,
            dyn_ty,
            ptr_dyn_ty,
            u8_slice_ty,
            fn_plain_ty,
            fn_closure_ty,
            fn_gen_step_ty,
            exc_packet_ty,
        }
    }
}

pub fn rt_span() -> SourceSpan {
    SourceSpan {
        file: "py3_runtime.py".to_owned(),
        start: 0,
        end: 0,
    }
}

/// Safe basic-block builder for `FunctionIrV2` that pre-initializes all local slots in block 0
/// so `verify_ir_v2` never reports `E-IR-UNINITIALIZED`.
pub struct FnBuilder {
    pub name: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub local_tys: Vec<TypeId>, // includes params at 0..params.len()
    pub free_dyn_temps: Vec<usize>,
    pub blocks: Vec<BlockIrV2>,
    pub cur_block: usize,
    pub terminated: bool,
    pub dyn_ty: TypeId,
}

impl FnBuilder {
    pub fn new(
        name: impl Into<String>,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        dyn_ty: TypeId,
    ) -> Self {
        let local_tys = params.clone();
        // Block 0 is the prologue block where all local declarations & zero-initializations go,
        // jumping immediately to Block 1 (body entry).
        let entry_prologue = BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Jump { target: 1 },
        };
        let body_start = BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        };
        Self {
            name: name.into(),
            params,
            results,
            local_tys,
            free_dyn_temps: Vec::new(),
            blocks: vec![entry_prologue, body_start],
            cur_block: 1,
            terminated: false,
            dyn_ty,
        }
    }

    pub fn alloc_local(&mut self, ty: TypeId) -> usize {
        let slot = self.local_tys.len();
        self.local_tys.push(ty);
        slot
    }

    pub fn alloc_dyn_temp(&mut self) -> usize {
        if let Some(slot) = self.free_dyn_temps.pop() {
            slot
        } else {
            self.alloc_local(self.dyn_ty)
        }
    }

    pub fn free_dyn_temp(&mut self, slot: usize) {
        self.free_dyn_temps.push(slot);
    }

    pub fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    pub fn switch_to(&mut self, block: usize) {
        self.cur_block = block;
        self.terminated = false;
    }

    pub fn emit(&mut self, inst: InstructionV2) {
        if !self.terminated {
            self.blocks[self.cur_block].instructions.push(inst);
        }
    }

    pub fn terminate(&mut self, term: TerminatorV2) {
        if !self.terminated {
            self.blocks[self.cur_block].terminator = term;
            self.terminated = true;
        }
    }

    pub fn jump(&mut self, target: usize) {
        self.terminate(TerminatorV2::Jump { target });
    }

    pub fn branch(&mut self, if_true: usize, if_false: usize) {
        self.terminate(TerminatorV2::Branch { if_true, if_false });
    }

    pub fn ret(&mut self, count: usize) {
        self.terminate(TerminatorV2::Return { count });
    }

    pub fn finish(mut self) -> FunctionIrV2 {
        // Populate block 0 with Local(slot, ty) + ZeroInit/DynConst(Null) + StoreLocal(slot)
        // for every non-parameter local slot.
        let mut init_insts = Vec::with_capacity((self.local_tys.len() - self.params.len()) * 3);
        for slot in self.params.len()..self.local_tys.len() {
            let ty = self.local_tys[slot];
            init_insts.push(InstructionV2::Local(slot, ty));
            if ty == self.dyn_ty {
                init_insts.push(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
            } else {
                init_insts.push(InstructionV2::ZeroInit(ty));
            }
            init_insts.push(InstructionV2::StoreLocal(slot));
        }
        self.blocks[0].instructions = init_insts;
        self.blocks[0].terminator = TerminatorV2::Jump { target: 1 };

        FunctionIrV2 {
            name: self.name,
            params: self.params,
            results: self.results,
            entry: 0,
            blocks: self.blocks,
        }
    }
}

/// Registry of emitted low-level atomic IR intrinsic function indices (`__ut_*`).
#[derive(Debug, Default)]
pub struct IntrinsicTable {
    /// Maps intrinsic name -> `(fn_idx, param_count)` where all params & result are `DynValue`.
    pub funcs: BTreeMap<String, (usize, usize)>,
    /// Per-class object allocator `(args, kwargs) -> Object(cid)` function index.
    pub class_allocs: BTreeMap<u32, usize>,
}
