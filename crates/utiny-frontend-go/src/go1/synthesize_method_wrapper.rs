use super::*;

impl GoTypeEnv {
    pub(super) fn synthesize_method_wrapper(
        &mut self,
        concrete: &GoType,
        embed_path: &[(usize, usize)],
        info: &MethodSigInfo,
    ) -> usize {
        let concrete_ir = self.intern_ir(concrete);
        let mut params = vec![concrete_ir];
        for p in &info.params {
            params.push(self.intern_ir(p));
        }
        let results: Vec<TypeId> = info.results.iter().map(|r| self.intern_ir(r)).collect();
        let mut insts = Vec::new();
        insts.push(InstructionV2::LoadLocal(0));
        if matches!(concrete, GoType::Pointer(_)) && !info.is_ptr_recv {
            insts.push(InstructionV2::LoadPtrAt {
                ptr_ty: concrete_ir,
                volatile: false,
                atomic: false,
                source: SourceSpan {
                    file: "main.go".to_owned(),
                    start: 0,
                    end: 0,
                },
            });
        }
        for &(sid, fidx) in embed_path {
            let sir = self.structs[sid].ir_id;
            insts.push(InstructionV2::ProjectField {
                ty: sir,
                field_idx: fidx,
            });
        }
        for i in 0..info.params.len() {
            insts.push(InstructionV2::LoadLocal(i + 1));
        }
        insts.push(InstructionV2::CallDirect {
            function: info.fn_index,
        });
        let name = format!(
            "__wrap${}${}${}",
            self.display_name(concrete),
            info.canonical_name,
            self.extra_functions.len()
        );
        self.alloc_extra_fn(FunctionIrV2 {
            name,
            params,
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: TerminatorV2::Return {
                    count: results.len(),
                },
            }],
        })
    }

    /// Precomputes ITables for all (non-empty interface, concrete type) pairs that satisfy the interface.
    pub(crate) fn precompute_all_itables(&mut self) {
        let iface_ids: Vec<usize> = self
            .interfaces
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.methods.is_empty())
            .map(|(i, _)| i)
            .collect();
        let mut candidates: Vec<GoType> = Vec::new();
        for ty in self.by_name.values() {
            if !matches!(self.underlying(ty), GoType::Interface(_)) {
                candidates.push(ty.clone());
                candidates.push(GoType::Pointer(Box::new(ty.clone())));
            }
        }
        for iid in iface_ids {
            for cand in &candidates {
                let _ = self.check_interface_impl(iid, cand, "main.go", 0..0);
            }
        }
    }

    pub(crate) fn lookup_type(&self, name: &str) -> Option<GoType> {
        GoType::from_builtin_name(name).or_else(|| self.by_name.get(name).cloned())
    }

    pub(crate) fn display_name(&self, ty: &GoType) -> String {
        match ty {
            GoType::Unit => "unit".to_owned(),
            GoType::Bool => "bool".to_owned(),
            GoType::Int => "int".to_owned(),
            GoType::Uint => "uint".to_owned(),
            GoType::Uintptr => "uintptr".to_owned(),
            GoType::Int8 => "int8".to_owned(),
            GoType::Int16 => "int16".to_owned(),
            GoType::Int32 => "int32".to_owned(),
            GoType::Int64 => "int64".to_owned(),
            GoType::Uint8 => "uint8".to_owned(),
            GoType::Uint16 => "uint16".to_owned(),
            GoType::Uint32 => "uint32".to_owned(),
            GoType::Uint64 => "uint64".to_owned(),
            GoType::Float32 => "float32".to_owned(),
            GoType::Float64 => "float64".to_owned(),
            GoType::Complex64 => "complex64".to_owned(),
            GoType::Complex128 => "complex128".to_owned(),
            GoType::String => "string".to_owned(),
            GoType::Pointer(elem) => format!("*{}", self.display_name(elem)),
            GoType::Slice(elem) => format!("[]{}", self.display_name(elem)),
            GoType::Array(elem, len) => format!("[{len}]{}", self.display_name(elem)),
            GoType::Map(k, v) => {
                format!("map[{}]{}", self.display_name(k), self.display_name(v))
            }
            GoType::Func { params, results } => {
                let ps: Vec<_> = params.iter().map(|p| self.display_name(p)).collect();
                let rs: Vec<_> = results.iter().map(|r| self.display_name(r)).collect();
                if rs.is_empty() {
                    format!("func({})", ps.join(", "))
                } else if rs.len() == 1 {
                    format!("func({}) {}", ps.join(", "), rs[0])
                } else {
                    format!("func({}) ({})", ps.join(", "), rs.join(", "))
                }
            }
            GoType::Interface(id) => self.interfaces[*id]
                .name
                .clone()
                .unwrap_or_else(|| "interface{}".to_owned()),
            GoType::Chan(elem, dir) => match dir {
                ChanDir::Both => format!("chan {}", self.display_name(elem)),
                ChanDir::SendOnly => format!("chan<- {}", self.display_name(elem)),
                ChanDir::RecvOnly => format!("<-chan {}", self.display_name(elem)),
            },
            GoType::Struct(id) => self.structs[*id].name.clone(),
            GoType::Named(id) => self.named[*id].name.clone(),
            GoType::Error => "<error>".to_owned(),
        }
    }

    pub(crate) fn underlying<'a>(&'a self, mut ty: &'a GoType) -> &'a GoType {
        while let GoType::Named(id) = ty {
            ty = &self.named[*id].underlying;
        }
        ty
    }

    pub(crate) fn intern_ir(&mut self, ty: &GoType) -> TypeId {
        match ty {
            GoType::Unit => self.table.unit_id(),
            GoType::Bool => self.table.bool_id(),
            GoType::Int | GoType::Int64 => self.table.i64_id(),
            GoType::Uint | GoType::Uintptr | GoType::Uint64 => self.table.u64_id(),
            GoType::Int8 => self.table.i8_id(),
            GoType::Int16 => self.table.i16_id(),
            GoType::Int32 => self.table.i32_id(),
            GoType::Uint8 => self.table.u8_id(),
            GoType::Uint16 => self.table.u16_id(),
            GoType::Uint32 => self.table.u32_id(),
            GoType::Float32 => self.table.f32_id(),
            GoType::Float64 => self.table.f64_id(),
            GoType::Complex64 => self.table.complex64_id(),
            GoType::Complex128 => self.table.complex128_id(),
            GoType::String => self.table.string_id(),
            GoType::Pointer(elem) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Pointer {
                    target: eid,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                })
            }
            GoType::Slice(elem) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Slice { elem: eid })
            }
            GoType::Array(elem, len) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Array {
                    elem: eid,
                    len: *len,
                })
            }
            GoType::Map(k, v) => {
                let kid = self.intern_ir(k);
                let vid = self.intern_ir(v);
                self.table.intern(TypeKind::Map {
                    key: kid,
                    value: vid,
                })
            }
            GoType::Func { params, results } => {
                let pids: Vec<_> = params.iter().map(|p| self.intern_ir(p)).collect();
                let rids: Vec<_> = results.iter().map(|r| self.intern_ir(r)).collect();
                self.table.intern(TypeKind::Func {
                    params: pids,
                    results: rids,
                    is_closure: true,
                })
            }
            GoType::Interface(id) => self.interfaces[*id].ir_id,
            GoType::Chan(elem, dir) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Chan {
                    elem: eid,
                    dir: *dir,
                })
            }
            GoType::Struct(id) => self.structs[*id].ir_id,
            GoType::Named(id) => self.named[*id].ir_id,
            GoType::Error => self.table.unit_id(),
        }
    }

    pub(crate) fn size_and_align(&self, ty: &GoType) -> Option<(u64, u64)> {
        Some(match ty {
            GoType::Unit => (0, 1),
            GoType::Bool | GoType::Int8 | GoType::Uint8 => (1, 1),
            GoType::Int16 | GoType::Uint16 => (2, 2),
            GoType::Int32 | GoType::Uint32 | GoType::Float32 => (4, 4),
            GoType::Int
            | GoType::Uint
            | GoType::Uintptr
            | GoType::Int64
            | GoType::Uint64
            | GoType::Float64 => (8, 8),
            GoType::Complex64 => (8, 4),
            GoType::Complex128 | GoType::String | GoType::Interface(_) => (16, 8),
            GoType::Pointer(_) | GoType::Map(_, _) | GoType::Func { .. } | GoType::Chan(_, _) => {
                (8, 8)
            }
            GoType::Slice(_) => (24, 8),
            GoType::Array(elem, len) => {
                let (es, ea) = self.size_and_align(elem)?;
                (es.checked_mul(*len)?, ea)
            }
            GoType::Struct(id) => (self.structs[*id].size, self.structs[*id].align),
            GoType::Named(id) => self.size_and_align(&self.named[*id].underlying)?,
            GoType::Error => (0, 1),
        })
    }

    pub(crate) fn is_comparable(&self, ty: &GoType) -> bool {
        match self.underlying(ty) {
            GoType::Error => true,
            GoType::Bool
            | GoType::Int
            | GoType::Uint
            | GoType::Uintptr
            | GoType::Int8
            | GoType::Int16
            | GoType::Int32
            | GoType::Int64
            | GoType::Uint8
            | GoType::Uint16
            | GoType::Uint32
            | GoType::Uint64
            | GoType::Float32
            | GoType::Float64
            | GoType::Complex64
            | GoType::Complex128
            | GoType::String
            | GoType::Pointer(_)
            | GoType::Interface(_)
            | GoType::Chan(_, _) => true,
            GoType::Array(elem, _) => self.is_comparable(elem),
            GoType::Struct(id) => self.structs[*id]
                .fields
                .iter()
                .all(|f| self.is_comparable(&f.ty)),
            _ => false,
        }
    }
}
