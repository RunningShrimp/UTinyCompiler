use super::*;

mod call;
mod cast;
mod chan;
mod compare;
mod consts;
mod control;
mod dyn_ops;
mod float_ops;
mod int_arith;
mod interface;
mod map;
mod memory;
mod misc;
mod ptr;
mod rc;
mod runtime;
mod slice;
mod slice_ops;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- instructions

    pub(super) fn emit_inst(&mut self, inst: &InstructionV2) -> DiagnosticResult<()> {
        self.cur_dbg = self
            .dbg_scope
            .and_then(|scope| span_of_inst(inst).and_then(|s| self.em.dwarf_location(s, scope)));
        // Clang requires EVERY instruction (incl. calls) inside a `!dbg` function to
        // carry a `!dbg` location. Instructions without a `SourceSpan` (e.g. CallDirect,
        // runtime glue) fall back to a line-0 location scoped to the function's
        // subprogram so `--debug` IR always validates.
        if self.cur_dbg.is_none() {
            if let Some(scope) = self.dbg_scope {
                self.cur_dbg = self.em.dwarf_location_line0(scope);
            }
        }
        match inst {
            InstructionV2::ConstUnit
            | InstructionV2::ConstBool(_)
            | InstructionV2::ConstInt { .. }
            | InstructionV2::ConstFloat { .. }
            | InstructionV2::ConstComplex { .. }
            | InstructionV2::ConstString(_)
            | InstructionV2::ConstNull(_)
            | InstructionV2::ConstFunc { .. }
            | InstructionV2::ZeroInit(_)
            | InstructionV2::Local(..) => self.emit_const_family(inst),
            InstructionV2::LoadLocal(_)
            | InstructionV2::StoreLocal(_)
            | InstructionV2::Drop
            | InstructionV2::MakeArray { .. }
            | InstructionV2::MakeStruct { .. }
            | InstructionV2::MakeUnion { .. }
            | InstructionV2::IndexArrayAt { .. }
            | InstructionV2::SetArrayElemAt { .. }
            | InstructionV2::ProjectField { .. }
            | InstructionV2::SetField { .. }
            | InstructionV2::ReadUnionFieldAt { .. }
            | InstructionV2::WriteUnionFieldAt { .. }
            | InstructionV2::WrapNamed { .. }
            | InstructionV2::UnwrapNamed { .. } => self.emit_memory_family(inst),
            InstructionV2::StackAllocAt { .. }
            | InstructionV2::HeapAllocAt { .. }
            | InstructionV2::GlobalCell { .. }
            | InstructionV2::HeapFreeAt { .. }
            | InstructionV2::MarkReadonly { .. }
            | InstructionV2::LoadPtrAt { .. }
            | InstructionV2::StorePtrAt { .. }
            | InstructionV2::PtrAddAt { .. }
            | InstructionV2::PtrDiffAt { .. }
            | InstructionV2::FieldPtr { .. } => self.emit_ptr_family(inst),
            InstructionV2::SliceMakeAt { .. }
            | InstructionV2::SliceSubAt { .. }
            | InstructionV2::SliceLen(_)
            | InstructionV2::SliceCap(_)
            | InstructionV2::SliceGetAt { .. } => self.emit_slice_family(inst),
            InstructionV2::SliceSetAt { .. }
            | InstructionV2::SliceAppendAt { .. }
            | InstructionV2::SliceCopyAt { .. }
            | InstructionV2::SliceFromArrayPtr { .. } => self.emit_slice_ops_family(inst),
            InstructionV2::StringLen
            | InstructionV2::StringIndexAt { .. }
            | InstructionV2::StringSliceAt { .. }
            | InstructionV2::StringConcatAt { .. }
            | InstructionV2::SelectAt { .. }
            | InstructionV2::DynBox { .. }
            | InstructionV2::DynUnboxAt { .. }
            | InstructionV2::DynConst { .. } => self.emit_runtime_family(inst),
            InstructionV2::IntOpAt { .. } => self.emit_int_family(inst),
            InstructionV2::FloatOpAt { .. } | InstructionV2::ComplexOpAt { .. } => {
                self.emit_float_family(inst)
            }
            InstructionV2::CompareAt { .. } | InstructionV2::Not => self.emit_compare_family(inst),
            InstructionV2::CastAt { .. } => self.emit_cast_family(inst),
            InstructionV2::CallDirect { .. }
            | InstructionV2::CallIndirectAt { .. }
            | InstructionV2::CallExtern { .. }
            | InstructionV2::CallDirectVariadic { .. }
            | InstructionV2::CallExternVariadic { .. }
            | InstructionV2::CallIndirectVariadic { .. }
            | InstructionV2::MakeClosure { .. }
            | InstructionV2::BuiltinAt { .. }
            | InstructionV2::SpawnGoroutineDirect { .. }
            | InstructionV2::SpawnGoroutineIndirect { .. } => self.emit_call_family(inst),
            InstructionV2::MakeInterface { .. }
            | InstructionV2::CallInterfaceAt { .. }
            | InstructionV2::TypeAssertAt { .. }
            | InstructionV2::WidenInterface { .. }
            | InstructionV2::InterfaceTypeId(_) => self.emit_interface_family(inst),
            InstructionV2::MapMake { .. }
            | InstructionV2::MapGetAt { .. }
            | InstructionV2::MapSetAt { .. }
            | InstructionV2::MapDeleteAt { .. }
            | InstructionV2::MapLen(_)
            | InstructionV2::MapEntriesAt { .. } => self.emit_map_family(inst),
            InstructionV2::ChanMakeAt { .. }
            | InstructionV2::ChanSendAt { .. }
            | InstructionV2::ChanRecvAt { .. }
            | InstructionV2::ChanCloseAt { .. }
            | InstructionV2::ChanLen(_)
            | InstructionV2::ChanCap(_) => self.emit_chan_family(inst),
            InstructionV2::DeferPush { .. }
            | InstructionV2::DeferRun { .. }
            | InstructionV2::PanicAt { .. }
            | InstructionV2::Recover { .. }
            | InstructionV2::TryPush { .. }
            | InstructionV2::TryPop
            | InstructionV2::ThrowAt { .. }
            | InstructionV2::CatchValue { .. }
            | InstructionV2::RethrowAt { .. }
            | InstructionV2::ClearException
            | InstructionV2::CleanupPush { .. } => self.emit_control_family(inst),
            InstructionV2::RcNewAt { .. }
            | InstructionV2::RcClone { .. }
            | InstructionV2::RcDropAt { .. }
            | InstructionV2::RcDerefAt { .. }
            | InstructionV2::RcAsPtrAt { .. }
            | InstructionV2::RcStrongCount { .. }
            | InstructionV2::RefCellNewAt { .. }
            | InstructionV2::RefCellBorrowAt { .. }
            | InstructionV2::RefCellReleaseAt { .. } => self.emit_rc_family(inst),
            InstructionV2::DynUnaryAt { .. }
            | InstructionV2::DynBinaryAt { .. }
            | InstructionV2::DynContainerAt { .. } => self.emit_dyn_family(inst),
            InstructionV2::ScopeEnter
            | InstructionV2::ScopeExit
            | InstructionV2::MakeTaggedEnum { .. }
            | InstructionV2::TaggedEnumTag { .. }
            | InstructionV2::TaggedEnumPayloadAt { .. } => self.emit_misc_family(inst),
            // W13-A (VA-1 D): the LLVM text route does not lower variadic
            // definitions or the va_list builtins; the C route does.
            InstructionV2::MarkVariadic
            | InstructionV2::VaStart { .. }
            | InstructionV2::VaEnd { .. }
            | InstructionV2::VaCopy { .. }
            | InstructionV2::VaArg { .. } => Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-INST",
                "variadic function definitions are not lowered by the llvm-ir backend".to_owned(),
                "build with --backend c11-emit: its C text keeps the va_list builtins (ABI-CC-07)",
            )),
            InstructionV2::FrameAddr { .. } | InstructionV2::ReturnAddr { .. } => {
                Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-INST",
                    "frame/return address builtins are not lowered by the llvm-ir backend"
                        .to_owned(),
                    "build with --backend c11-emit: its C text keeps the clang builtins",
                ))
            }
            InstructionV2::AsmAt { .. } => Err(native_codegen_error(
                "E-NATIVE-ASM",
                "inline assembly is not representable in the llvm-ir backend",
                "emit through c11-emit (c11-native profile) instead; the VM refuses it as E-VM-ASM",
            )),
        } // NOTE (M3-d complete): every `InstructionV2` variant is lowered above,
        // so this match is intentionally exhaustive with no catch-all — adding a
        // future variant without a lowering arm is a compile-time error (TDD net).
    }
}
