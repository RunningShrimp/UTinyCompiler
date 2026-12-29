//! C11 `--sanitize=undefined` (UBSan) runtime instrumentation matching `clang-18` / `libubsan` ABI.
//!
//! Emits internal metadata globals (`SourceFilename`, `TypeDescriptor`, mutable `*Data` structs
//! so `libubsan` can atomically set bit 0 of `Loc.Filename` for report deduplication) and calls
//! to `__ubsan_handle_*`. Explicit imports only; no glob super imports.

use std::collections::BTreeMap;

use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    BinOp, GlobalData, GlobalId, GlobalInit, ICmpPred, Inst, Linkage, SsaType, SsaTypeTable,
    SymbolRef, TypeId as SsaTypeId, ValueId,
};

use crate::c_v2::lower::{FuncLower, ModuleLowerer};
use crate::c_v2::types::{CTypeArena, CTypeKind, TypeId as CTypeId};

#[derive(Default)]
pub(super) struct UbsanState {
    src_globals: BTreeMap<String, GlobalId>,
    type_descs: BTreeMap<(u16, u16, String), GlobalId>,
    loc_ty: Option<SsaTypeId>,
    overflow_data_ty: Option<SsaTypeId>,
    shift_data_ty: Option<SsaTypeId>,
    mismatch_data_ty: Option<SsaTypeId>,
    next_id: u32,
}

impl UbsanState {
    pub(super) fn new() -> Self {
        Self::default()
    }
}

fn describe_c_type(types: &CTypeArena, c_ty: CTypeId) -> String {
    match &types.get(c_ty).kind {
        CTypeKind::Void => "'void'".to_owned(),
        CTypeKind::Bool => "'_Bool'".to_owned(),
        CTypeKind::Char => "'char'".to_owned(),
        CTypeKind::SChar => "'signed char'".to_owned(),
        CTypeKind::UChar => "'unsigned char'".to_owned(),
        CTypeKind::Short => "'short'".to_owned(),
        CTypeKind::UShort => "'unsigned short'".to_owned(),
        CTypeKind::Int => "'int'".to_owned(),
        CTypeKind::UInt => "'unsigned int'".to_owned(),
        CTypeKind::Long => "'long'".to_owned(),
        CTypeKind::ULong => "'unsigned long'".to_owned(),
        CTypeKind::LLong => "'long long'".to_owned(),
        CTypeKind::ULLong => "'unsigned long long'".to_owned(),
        CTypeKind::Int128 => "'__int128'".to_owned(),
        CTypeKind::UInt128 => "'unsigned __int128'".to_owned(),
        CTypeKind::Float => "'float'".to_owned(),
        CTypeKind::Double => "'double'".to_owned(),
        CTypeKind::LongDouble => "'long double'".to_owned(),
        CTypeKind::Float128 => "'__float128'".to_owned(),
        CTypeKind::Ptr(_) => "'void *'".to_owned(),
        CTypeKind::Record(rid) => {
            let rec = types.record(*rid);
            let kw = match rec.kind {
                crate::c_v2::RecordKind::Struct => "struct",
                crate::c_v2::RecordKind::Union => "union",
            };
            match &rec.tag {
                Some(tag) if !tag.is_empty() => format!("'{kw} {tag}'"),
                _ => format!("'{kw} <anonymous>'"),
            }
        }
        CTypeKind::Enum(_) => "'enum'".to_owned(),
        CTypeKind::BitInt { bits, signed } => {
            if *signed {
                format!("'_BitInt({bits})'")
            } else {
                format!("'unsigned _BitInt({bits})'")
            }
        }
        _ => "'<type>'".to_owned(),
    }
}

impl<'a> ModuleLowerer<'a> {
    fn ubsan_ptr_bits(&self) -> u16 {
        u16::from(self.config.target.pointer_width) * 8
    }

    fn ubsan_loc_type(&mut self) -> SsaTypeId {
        if let Some(ty) = self.ubsan.loc_ty {
            return ty;
        }
        let ty = self.intern_type(SsaType::Struct {
            fields: vec![SsaTypeTable::PTR, SsaTypeTable::I32, SsaTypeTable::I32],
            name: None,
            packed: false,
        });
        self.ubsan.loc_ty = Some(ty);
        ty
    }

    fn ubsan_overflow_data_type(&mut self) -> SsaTypeId {
        if let Some(ty) = self.ubsan.overflow_data_ty {
            return ty;
        }
        let loc_ty = self.ubsan_loc_type();
        let ty = self.intern_type(SsaType::Struct {
            fields: vec![loc_ty, SsaTypeTable::PTR],
            name: None,
            packed: false,
        });
        self.ubsan.overflow_data_ty = Some(ty);
        ty
    }

    fn ubsan_shift_data_type(&mut self) -> SsaTypeId {
        if let Some(ty) = self.ubsan.shift_data_ty {
            return ty;
        }
        let loc_ty = self.ubsan_loc_type();
        let ty = self.intern_type(SsaType::Struct {
            fields: vec![loc_ty, SsaTypeTable::PTR, SsaTypeTable::PTR],
            name: None,
            packed: false,
        });
        self.ubsan.shift_data_ty = Some(ty);
        ty
    }

    fn ubsan_mismatch_data_type(&mut self) -> SsaTypeId {
        if let Some(ty) = self.ubsan.mismatch_data_ty {
            return ty;
        }
        let loc_ty = self.ubsan_loc_type();
        let ty = self.intern_type(SsaType::Struct {
            fields: vec![
                loc_ty,
                SsaTypeTable::PTR,
                SsaTypeTable::I8,
                SsaTypeTable::I8,
            ],
            name: None,
            packed: false,
        });
        self.ubsan.mismatch_data_ty = Some(ty);
        ty
    }

    fn ubsan_source_filename_global(&mut self, file: &str) -> GlobalId {
        if let Some(&gid) = self.ubsan.src_globals.get(file) {
            return gid;
        }
        let mut bytes = file.as_bytes().to_vec();
        bytes.push(0);
        let id = self.ubsan.next_id;
        self.ubsan.next_id += 1;
        let ty = self.intern_type(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: bytes.len() as u64,
        });
        let gid = self.mb.add_global(GlobalData {
            name: format!(".ubsan.src.{id}"),
            ty,
            linkage: Linkage::Internal,
            is_const: true,
            align: 1,
            section: None,
            init: GlobalInit::Bytes(bytes),
            span: None,
        });
        self.global_types.insert(gid, ty);
        self.ubsan.src_globals.insert(file.to_owned(), gid);
        gid
    }

    fn ubsan_type_descriptor(&mut self, c_ty: CTypeId, ssa_ty: SsaTypeId) -> GlobalId {
        let name = describe_c_type(&self.checked.types, c_ty);
        let (type_kind, type_info) = match self.type_cache.int_bits(ssa_ty) {
            Some(bits) if bits.is_power_of_two() && self.c_is_int_or_enum_or_bool(c_ty) => {
                let is_signed = self.c_is_signed(c_ty);
                let info = ((bits.trailing_zeros() as u16) << 1) | u16::from(is_signed);
                (0u16, info)
            }
            _ => (0xffffu16, 0u16),
        };
        let key = (type_kind, type_info, name.clone());
        if let Some(&gid) = self.ubsan.type_descs.get(&key) {
            return gid;
        }
        let mut bytes = name.into_bytes();
        bytes.push(0);
        let arr_ty = self.intern_type(SsaType::Array {
            elem: SsaTypeTable::I8,
            len: bytes.len() as u64,
        });
        let td_ty = self.intern_type(SsaType::Struct {
            fields: vec![SsaTypeTable::I16, SsaTypeTable::I16, arr_ty],
            name: None,
            packed: false,
        });
        let id = self.ubsan.next_id;
        self.ubsan.next_id += 1;
        let init = GlobalInit::Aggregate(vec![
            GlobalInit::Int {
                ty: SsaTypeTable::I16,
                value: u128::from(type_kind),
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I16,
                value: u128::from(type_info),
            },
            GlobalInit::Bytes(bytes),
        ]);
        let gid = self.mb.add_global(GlobalData {
            name: format!(".ubsan.ty.{id}"),
            ty: td_ty,
            linkage: Linkage::Internal,
            is_const: true,
            align: 2,
            section: None,
            init,
            span: None,
        });
        self.global_types.insert(gid, td_ty);
        self.ubsan.type_descs.insert(key, gid);
        gid
    }

    fn c_is_int_or_enum_or_bool(&self, c_ty: CTypeId) -> bool {
        matches!(
            self.checked.types.get(c_ty).kind,
            CTypeKind::Bool
                | CTypeKind::Char
                | CTypeKind::SChar
                | CTypeKind::UChar
                | CTypeKind::Short
                | CTypeKind::UShort
                | CTypeKind::Int
                | CTypeKind::UInt
                | CTypeKind::Long
                | CTypeKind::ULong
                | CTypeKind::LLong
                | CTypeKind::ULLong
                | CTypeKind::Int128
                | CTypeKind::UInt128
                | CTypeKind::Enum(_)
                | CTypeKind::BitInt { .. }
        )
    }

    fn ubsan_source_location(&mut self, span: &SourceSpan) -> GlobalInit {
        let file = if !span.file.is_empty() {
            span.file.clone()
        } else {
            self.config
                .source_file
                .clone()
                .unwrap_or_else(|| "<unknown>".to_owned())
        };
        let (line, col) = if span.file.is_empty() && span.start == 0 {
            (0u32, 0u32)
        } else {
            self.lookup_line_col(&file, span.start)
        };
        let src_gid = self.ubsan_source_filename_global(&file);
        GlobalInit::Aggregate(vec![
            GlobalInit::SymbolAddr(SymbolRef::Global(src_gid)),
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: u128::from(line),
            },
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: u128::from(col),
            },
        ])
    }

    fn ubsan_add_mutable_data(&mut self, ty: SsaTypeId, init: GlobalInit) -> GlobalId {
        let id = self.ubsan.next_id;
        self.ubsan.next_id += 1;
        // CRITICAL: libubsan atomically sets bit 0 of Data->Loc.Filename in place
        // for report deduplication, so `*Data` MUST be writable (`is_const: false`).
        let gid = self.mb.add_global(GlobalData {
            name: format!(".ubsan.data.{id}"),
            ty,
            linkage: Linkage::Internal,
            is_const: false,
            align: 8,
            section: None,
            init,
            span: None,
        });
        self.global_types.insert(gid, ty);
        gid
    }

    fn ubsan_overflow_data(
        &mut self,
        span: &SourceSpan,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
    ) -> GlobalId {
        let loc = self.ubsan_source_location(span);
        let td = self.ubsan_type_descriptor(c_ty, ssa_ty);
        let data_ty = self.ubsan_overflow_data_type();
        self.ubsan_add_mutable_data(
            data_ty,
            GlobalInit::Aggregate(vec![loc, GlobalInit::SymbolAddr(SymbolRef::Global(td))]),
        )
    }

    fn ubsan_shift_data(
        &mut self,
        span: &SourceSpan,
        lhs_c_ty: CTypeId,
        lhs_ssa: SsaTypeId,
        rhs_c_ty: CTypeId,
        rhs_ssa: SsaTypeId,
    ) -> GlobalId {
        let loc = self.ubsan_source_location(span);
        let lhs_td = self.ubsan_type_descriptor(lhs_c_ty, lhs_ssa);
        let rhs_td = self.ubsan_type_descriptor(rhs_c_ty, rhs_ssa);
        let data_ty = self.ubsan_shift_data_type();
        self.ubsan_add_mutable_data(
            data_ty,
            GlobalInit::Aggregate(vec![
                loc,
                GlobalInit::SymbolAddr(SymbolRef::Global(lhs_td)),
                GlobalInit::SymbolAddr(SymbolRef::Global(rhs_td)),
            ]),
        )
    }

    fn ubsan_mismatch_data(
        &mut self,
        span: &SourceSpan,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        log_align: u8,
        check_kind: u8,
    ) -> GlobalId {
        let loc = self.ubsan_source_location(span);
        let td = self.ubsan_type_descriptor(c_ty, ssa_ty);
        let data_ty = self.ubsan_mismatch_data_type();
        self.ubsan_add_mutable_data(
            data_ty,
            GlobalInit::Aggregate(vec![
                loc,
                GlobalInit::SymbolAddr(SymbolRef::Global(td)),
                GlobalInit::Int {
                    ty: SsaTypeTable::I8,
                    value: u128::from(log_align),
                },
                GlobalInit::Int {
                    ty: SsaTypeTable::I8,
                    value: u128::from(check_kind),
                },
            ]),
        )
    }
}

impl<'a, 'b> FuncLower<'a, 'b> {
    fn ubsan_to_value_handle(
        &mut self,
        val: ValueId,
        ssa_ty: SsaTypeId,
        span: &SourceSpan,
    ) -> ValueId {
        let vh_ty = self.ml.ptr_int_ty;
        if ssa_ty == vh_ty {
            val
        } else {
            self.cast_int(val, ssa_ty, vh_ty, false, Some(span))
        }
    }

    fn ubsan_emit_trap_call(
        &mut self,
        no_ub: ValueId,
        handler_name: &str,
        data_gid: GlobalId,
        args: &[ValueId],
        span: &SourceSpan,
    ) {
        let bad_bb = self.new_block("ubsan.bad");
        let cont_bb = self.new_block("ubsan.cont");
        self.terminate(utiny_ir::ssa::Term::CondBr {
            cond: no_ub,
            then_bb: cont_bb,
            else_bb: bad_bb,
        });
        self.switch_to_block(bad_bb);
        let data_ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(data_gid),
            },
            Some(span),
        );
        let vh_ty = self.ml.ptr_int_ty;
        let mut params = Vec::with_capacity(1 + args.len());
        params.push(SsaTypeTable::PTR);
        params.resize(1 + args.len(), vh_ty);
        let callee = self
            .ml
            .get_or_declare_func(handler_name, params, SsaTypeTable::VOID, false);
        let mut call_args = Vec::with_capacity(1 + args.len());
        call_args.push(data_ptr);
        call_args.extend_from_slice(args);
        self.emit(
            SsaTypeTable::VOID,
            Inst::Call {
                callee,
                args: call_args,
            },
            Some(span),
        );
        self.terminate(utiny_ir::ssa::Term::Br(cont_bb));
        self.switch_to_block(cont_bb);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ubsan_check_signed_add_sub(
        &mut self,
        is_add: bool,
        lhs: ValueId,
        rhs: ValueId,
        res: ValueId,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        span: &SourceSpan,
    ) {
        let Some(bits) = self.ml.type_cache.int_bits(ssa_ty) else {
            return;
        };
        if bits == 0 || bits > self.ml.ubsan_ptr_bits() {
            return;
        }
        // Signed Add: ((res ^ lhs) & (res ^ rhs)) < 0
        // Signed Sub: ((lhs ^ rhs) & (lhs ^ res)) < 0
        let (x1, x2) = if is_add {
            (
                self.emit(
                    ssa_ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: res,
                        rhs: lhs,
                    },
                    Some(span),
                ),
                self.emit(
                    ssa_ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs: res,
                        rhs,
                    },
                    Some(span),
                ),
            )
        } else {
            (
                self.emit(
                    ssa_ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs,
                    },
                    Some(span),
                ),
                self.emit(
                    ssa_ty,
                    Inst::BinOp {
                        op: BinOp::Xor,
                        lhs,
                        rhs: res,
                    },
                    Some(span),
                ),
            )
        };
        let combined = self.emit(
            ssa_ty,
            Inst::BinOp {
                op: BinOp::And,
                lhs: x1,
                rhs: x2,
            },
            Some(span),
        );
        let zero = self.emit_const_int(ssa_ty, 0, Some(span));
        let no_ovf = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Sge,
                lhs: combined,
                rhs: zero,
            },
            Some(span),
        );
        let data_gid = self.ml.ubsan_overflow_data(span, c_ty, ssa_ty);
        let lv = self.ubsan_to_value_handle(lhs, ssa_ty, span);
        let rv = self.ubsan_to_value_handle(rhs, ssa_ty, span);
        let handler = if is_add {
            "__ubsan_handle_add_overflow"
        } else {
            "__ubsan_handle_sub_overflow"
        };
        self.ubsan_emit_trap_call(no_ovf, handler, data_gid, &[lv, rv], span);
    }

    pub(super) fn ubsan_check_signed_mul(
        &mut self,
        lhs: ValueId,
        rhs: ValueId,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        span: &SourceSpan,
    ) {
        let Some(bits) = self.ml.type_cache.int_bits(ssa_ty) else {
            return;
        };
        if bits == 0 || bits > self.ml.ubsan_ptr_bits() {
            return;
        }
        let wide_bits = if bits <= 32 { 64 } else { 128 };
        let wide_ty = self.ml.int_ssa_ty(wide_bits);
        let aw = self.cast_int(lhs, ssa_ty, wide_ty, true, Some(span));
        let bw = self.cast_int(rhs, ssa_ty, wide_ty, true, Some(span));
        let prod = self.emit(
            wide_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: aw,
                rhs: bw,
            },
            Some(span),
        );
        let trunc = self.cast_int(prod, wide_ty, ssa_ty, true, Some(span));
        let back = self.cast_int(trunc, ssa_ty, wide_ty, true, Some(span));
        let no_ovf = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Eq,
                lhs: back,
                rhs: prod,
            },
            Some(span),
        );
        let data_gid = self.ml.ubsan_overflow_data(span, c_ty, ssa_ty);
        let lv = self.ubsan_to_value_handle(lhs, ssa_ty, span);
        let rv = self.ubsan_to_value_handle(rhs, ssa_ty, span);
        self.ubsan_emit_trap_call(
            no_ovf,
            "__ubsan_handle_mul_overflow",
            data_gid,
            &[lv, rv],
            span,
        );
    }

    pub(super) fn ubsan_check_signed_negate(
        &mut self,
        operand: ValueId,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        span: &SourceSpan,
    ) {
        let Some(bits) = self.ml.type_cache.int_bits(ssa_ty) else {
            return;
        };
        if bits == 0 || bits > self.ml.ubsan_ptr_bits() {
            return;
        }
        let min_val = 1u128 << (bits - 1);
        let min_v = self.emit_const_int(ssa_ty, min_val, Some(span));
        let no_ovf = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: operand,
                rhs: min_v,
            },
            Some(span),
        );
        let data_gid = self.ml.ubsan_overflow_data(span, c_ty, ssa_ty);
        let ov = self.ubsan_to_value_handle(operand, ssa_ty, span);
        self.ubsan_emit_trap_call(
            no_ovf,
            "__ubsan_handle_negate_overflow",
            data_gid,
            &[ov],
            span,
        );
    }

    pub(super) fn ubsan_check_divrem(
        &mut self,
        signed: bool,
        lhs: ValueId,
        rhs: ValueId,
        c_ty: CTypeId,
        ssa_ty: SsaTypeId,
        span: &SourceSpan,
    ) {
        let Some(bits) = self.ml.type_cache.int_bits(ssa_ty) else {
            return;
        };
        if bits == 0 || bits > self.ml.ubsan_ptr_bits() {
            return;
        }
        let zero = self.emit_const_int(ssa_ty, 0, Some(span));
        let non_zero = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: rhs,
                rhs: zero,
            },
            Some(span),
        );
        let ok = if signed {
            let min_val = 1u128 << (bits - 1);
            let min_v = self.emit_const_int(ssa_ty, min_val, Some(span));
            let neg_one = self.emit_const_int(ssa_ty, u128::MAX, Some(span));
            let is_min = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Eq,
                    lhs,
                    rhs: min_v,
                },
                Some(span),
            );
            let is_neg1 = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Eq,
                    lhs: rhs,
                    rhs: neg_one,
                },
                Some(span),
            );
            let is_min_div_neg1 = self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: is_min,
                    rhs: is_neg1,
                },
                Some(span),
            );
            let one_i1 = self.emit_const_int(SsaTypeTable::I1, 1, Some(span));
            let not_ovf = self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::Xor,
                    lhs: is_min_div_neg1,
                    rhs: one_i1,
                },
                Some(span),
            );
            self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: non_zero,
                    rhs: not_ovf,
                },
                Some(span),
            )
        } else {
            non_zero
        };
        let data_gid = self.ml.ubsan_overflow_data(span, c_ty, ssa_ty);
        let lv = self.ubsan_to_value_handle(lhs, ssa_ty, span);
        let rv = self.ubsan_to_value_handle(rhs, ssa_ty, span);
        self.ubsan_emit_trap_call(
            ok,
            "__ubsan_handle_divrem_overflow",
            data_gid,
            &[lv, rv],
            span,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ubsan_check_shift(
        &mut self,
        is_shl: bool,
        lhs: ValueId,
        lhs_c_ty: CTypeId,
        lhs_ssa: SsaTypeId,
        rhs: ValueId,
        rhs_c_ty: CTypeId,
        rhs_ssa: SsaTypeId,
        span: &SourceSpan,
    ) {
        let (Some(lhs_bits), Some(rhs_bits)) = (
            self.ml.type_cache.int_bits(lhs_ssa),
            self.ml.type_cache.int_bits(rhs_ssa),
        ) else {
            return;
        };
        let ptr_bits = self.ml.ubsan_ptr_bits();
        if lhs_bits == 0 || rhs_bits == 0 || lhs_bits > ptr_bits || rhs_bits > ptr_bits {
            return;
        }
        let lhs_signed = self.ml.c_is_signed(lhs_c_ty);
        let w_in_rhs = self.emit_const_int(rhs_ssa, u128::from(lhs_bits), Some(span));
        let rhs_ok = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ult,
                lhs: rhs,
                rhs: w_in_rhs,
            },
            Some(span),
        );
        let data_gid = self
            .ml
            .ubsan_shift_data(span, lhs_c_ty, lhs_ssa, rhs_c_ty, rhs_ssa);
        if is_shl && lhs_signed {
            let in_range_bb = self.new_block("ubsan.sh_range");
            let bad_bb = self.new_block("ubsan.sh_bad");
            let cont_bb = self.new_block("ubsan.sh_cont");
            self.terminate(utiny_ir::ssa::Term::CondBr {
                cond: rhs_ok,
                then_bb: in_range_bb,
                else_bb: bad_bb,
            });
            self.switch_to_block(in_range_bb);
            // Safe because rhs < lhs_bits in this branch.
            let rhs_as_lhs = self.cast_int(rhs, rhs_ssa, lhs_ssa, false, Some(span));
            let w_minus_1 = self.emit_const_int(lhs_ssa, u128::from(lhs_bits - 1), Some(span));
            let shift_amt = self.emit(
                lhs_ssa,
                Inst::BinOp {
                    op: BinOp::Sub,
                    lhs: w_minus_1,
                    rhs: rhs_as_lhs,
                },
                Some(span),
            );
            let shifted = self.emit(
                lhs_ssa,
                Inst::BinOp {
                    op: BinOp::LShr,
                    lhs,
                    rhs: shift_amt,
                },
                Some(span),
            );
            let zero = self.emit_const_int(lhs_ssa, 0, Some(span));
            let no_ovf = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Eq,
                    lhs: shifted,
                    rhs: zero,
                },
                Some(span),
            );
            self.terminate(utiny_ir::ssa::Term::CondBr {
                cond: no_ovf,
                then_bb: cont_bb,
                else_bb: bad_bb,
            });
            self.switch_to_block(bad_bb);
            let data_ptr = self.emit(
                SsaTypeTable::PTR,
                Inst::ConstAddr {
                    sym: SymbolRef::Global(data_gid),
                },
                Some(span),
            );
            let lv = self.ubsan_to_value_handle(lhs, lhs_ssa, span);
            let rv = self.ubsan_to_value_handle(rhs, rhs_ssa, span);
            let vh_ty = self.ml.ptr_int_ty;
            let callee = self.ml.get_or_declare_func(
                "__ubsan_handle_shift_out_of_bounds",
                vec![SsaTypeTable::PTR, vh_ty, vh_ty],
                SsaTypeTable::VOID,
                false,
            );
            self.emit(
                SsaTypeTable::VOID,
                Inst::Call {
                    callee,
                    args: vec![data_ptr, lv, rv],
                },
                Some(span),
            );
            self.terminate(utiny_ir::ssa::Term::Br(cont_bb));
            self.switch_to_block(cont_bb);
        } else {
            let lv = self.ubsan_to_value_handle(lhs, lhs_ssa, span);
            let rv = self.ubsan_to_value_handle(rhs, rhs_ssa, span);
            self.ubsan_emit_trap_call(
                rhs_ok,
                "__ubsan_handle_shift_out_of_bounds",
                data_gid,
                &[lv, rv],
                span,
            );
        }
    }

    pub(super) fn ubsan_check_lvalue_bases(
        &mut self,
        bases: &[(ValueId, CTypeId, u32)],
        span: &SourceSpan,
    ) {
        for &(ptr, c_ty, align) in bases {
            // TypeCheckKind = 3 matches clang-18 member access check.
            self.ubsan_check_type_mismatch_kind(ptr, c_ty, align, 3, span);
        }
    }

    pub(super) fn ubsan_check_type_mismatch(
        &mut self,
        ptr: ValueId,
        c_ty: CTypeId,
        align: u32,
        is_store: bool,
        span: &SourceSpan,
    ) {
        self.ubsan_check_type_mismatch_kind(ptr, c_ty, align, u8::from(is_store), span);
    }

    fn ubsan_check_type_mismatch_kind(
        &mut self,
        ptr: ValueId,
        c_ty: CTypeId,
        align: u32,
        check_kind: u8,
        span: &SourceSpan,
    ) {
        if self.entry_allocas.contains(&ptr) {
            return;
        }
        let vh_ty = self.ml.ptr_int_ty;
        let ptr_int = self.emit(
            vh_ty,
            Inst::PtrToInt {
                val: ptr,
                to: vh_ty,
            },
            Some(span),
        );
        let zero = self.emit_const_int(vh_ty, 0, Some(span));
        let non_null = self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: ptr_int,
                rhs: zero,
            },
            Some(span),
        );
        let (ok, log_align) = if align > 1 && align.is_power_of_two() {
            let mask = self.emit_const_int(vh_ty, u128::from(align - 1), Some(span));
            let masked = self.emit(
                vh_ty,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: ptr_int,
                    rhs: mask,
                },
                Some(span),
            );
            let aligned = self.emit(
                SsaTypeTable::I1,
                Inst::ICmp {
                    pred: ICmpPred::Eq,
                    lhs: masked,
                    rhs: zero,
                },
                Some(span),
            );
            let both = self.emit(
                SsaTypeTable::I1,
                Inst::BinOp {
                    op: BinOp::And,
                    lhs: non_null,
                    rhs: aligned,
                },
                Some(span),
            );
            (both, align.trailing_zeros() as u8)
        } else {
            (non_null, 0u8)
        };
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let data_gid = self
            .ml
            .ubsan_mismatch_data(span, c_ty, ssa_ty, log_align, check_kind);
        self.ubsan_emit_trap_call(
            ok,
            "__ubsan_handle_type_mismatch_v1",
            data_gid,
            &[ptr_int],
            span,
        );
    }
}
