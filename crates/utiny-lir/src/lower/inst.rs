use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    // ---- instructions ----------------------------------------------------
    pub(super) fn lower_inst(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstUnit
            | InstructionV2::ScopeEnter
            | InstructionV2::ScopeExit
            | InstructionV2::Local(..) => {}
            InstructionV2::ConstBool(..)
            | InstructionV2::ConstInt { .. }
            | InstructionV2::ConstFloat { .. }
            | InstructionV2::ConstNull(..)
            | InstructionV2::ConstString(..)
            | InstructionV2::ConstFunc { .. }
            | InstructionV2::DynConst { .. }
            | InstructionV2::ZeroInit(..) => self.lower_inst_const(inst, stack)?,
            InstructionV2::DynBox { .. }
            | InstructionV2::DynUnboxAt { .. }
            | InstructionV2::DynUnaryAt { .. }
            | InstructionV2::DynBinaryAt { .. }
            | InstructionV2::DynContainerAt { .. } => self.lower_inst_dyn(inst, stack)?,
            InstructionV2::LoadLocal(..) | InstructionV2::StoreLocal(..) => {
                self.lower_inst_local(inst, stack)?
            }
            InstructionV2::MakeArray { .. }
            | InstructionV2::MakeStruct { .. }
            | InstructionV2::MakeUnion { .. } => self.lower_inst_make(inst, stack)?,
            InstructionV2::MakeTaggedEnum { .. }
            | InstructionV2::TaggedEnumTag { .. }
            | InstructionV2::TaggedEnumPayloadAt { .. } => self.lower_inst_enum(inst, stack)?,
            InstructionV2::IndexArrayAt { .. } | InstructionV2::SetArrayElemAt { .. } => {
                self.lower_inst_array(inst, stack)?
            }
            InstructionV2::SliceMakeAt { .. }
            | InstructionV2::SliceSubAt { .. }
            | InstructionV2::SliceLen(_)
            | InstructionV2::SliceCap(_)
            | InstructionV2::SliceGetAt { .. }
            | InstructionV2::SliceSetAt { .. }
            | InstructionV2::SliceAppendAt { .. }
            | InstructionV2::SliceCopyAt { .. } => self.lower_inst_slice(inst, stack)?,
            InstructionV2::StringLen
            | InstructionV2::StringIndexAt { .. }
            | InstructionV2::StringSliceAt { .. }
            | InstructionV2::StringConcatAt { .. } => self.lower_inst_str(inst, stack)?,
            InstructionV2::MapMake { .. }
            | InstructionV2::MapGetAt { .. }
            | InstructionV2::MapSetAt { .. }
            | InstructionV2::MapDeleteAt { .. }
            | InstructionV2::MapLen(..)
            | InstructionV2::MapEntriesAt { .. } => self.lower_inst_map(inst, stack)?,
            InstructionV2::ProjectField { .. }
            | InstructionV2::SetField { .. }
            | InstructionV2::FieldPtr { .. } => self.lower_inst_field(inst, stack)?,
            InstructionV2::ReadUnionFieldAt { .. } | InstructionV2::WriteUnionFieldAt { .. } => {
                self.lower_inst_union(inst, stack)?
            }
            InstructionV2::WrapNamed { .. } | InstructionV2::UnwrapNamed { .. } => {
                self.lower_inst_wrapper(inst, stack)?
            }
            InstructionV2::StackAllocAt { .. }
            | InstructionV2::HeapAllocAt { .. }
            | InstructionV2::GlobalCell { .. }
            | InstructionV2::HeapFreeAt { .. } => self.lower_inst_alloc(inst, stack)?,
            InstructionV2::MarkReadonly { .. }
            | InstructionV2::LoadPtrAt { .. }
            | InstructionV2::StorePtrAt { .. }
            | InstructionV2::PtrAddAt { .. }
            | InstructionV2::PtrDiffAt { .. } => self.lower_inst_ptr(inst, stack)?,
            InstructionV2::IntOpAt { .. } => self.lower_inst_int(inst, stack)?,
            InstructionV2::FloatOpAt { .. } => self.lower_inst_float(inst, stack)?,
            InstructionV2::ComplexOpAt { .. } => self.lower_inst_complex(inst, stack)?,
            InstructionV2::CompareAt { .. } | InstructionV2::Not => {
                self.lower_inst_cmp(inst, stack)?
            }
            InstructionV2::CastAt { .. } => self.lower_inst_cast(inst, stack)?,
            InstructionV2::CallDirect { .. }
            | InstructionV2::CallExtern { .. }
            | InstructionV2::CallDirectVariadic { .. }
            | InstructionV2::CallExternVariadic { .. } => self.lower_inst_call(inst, stack)?,
            InstructionV2::MakeClosure { .. }
            | InstructionV2::CallIndirectAt { .. }
            | InstructionV2::CallIndirectVariadic { .. } => self.lower_inst_closure(inst, stack)?,
            InstructionV2::MakeInterface { .. }
            | InstructionV2::WidenInterface { .. }
            | InstructionV2::CallInterfaceAt { .. }
            | InstructionV2::TypeAssertAt { .. }
            | InstructionV2::InterfaceTypeId(..) => self.lower_inst_interface(inst, stack)?,
            InstructionV2::ChanMakeAt { .. }
            | InstructionV2::ChanSendAt { .. }
            | InstructionV2::ChanRecvAt { .. }
            | InstructionV2::ChanCloseAt { .. }
            | InstructionV2::ChanLen(..)
            | InstructionV2::ChanCap(..) => self.lower_inst_chan(inst, stack)?,
            InstructionV2::SpawnGoroutineDirect { .. }
            | InstructionV2::SpawnGoroutineIndirect { .. } => self.lower_inst_spawn(inst, stack)?,
            InstructionV2::SelectAt { .. } => self.lower_inst_select(inst, stack)?,
            InstructionV2::DeferPush { .. } | InstructionV2::DeferRun { .. } => {
                self.lower_inst_defer(inst, stack)?
            }
            InstructionV2::TryPush { .. }
            | InstructionV2::TryPop
            | InstructionV2::ThrowAt { .. }
            | InstructionV2::CatchValue { .. }
            | InstructionV2::RethrowAt { .. }
            | InstructionV2::ClearException => self.lower_inst_exception(inst, stack)?,
            InstructionV2::BuiltinAt { .. } => self.lower_inst_builtin(inst, stack)?,
            InstructionV2::VaStart { .. }
            | InstructionV2::VaEnd { .. }
            | InstructionV2::VaCopy { .. }
            | InstructionV2::VaArg { .. } => self.lower_inst_va(inst, stack)?,
            InstructionV2::MarkVariadic => self.emit(LirInst::MarkVariadic),
            InstructionV2::FrameAddr { .. } | InstructionV2::ReturnAddr { .. } => {
                self.lower_inst_addr(inst, stack)?
            }
            InstructionV2::Drop => self.lower_inst_drop(inst, stack)?,
            InstructionV2::AsmAt { .. } => self.lower_inst_asm(inst, stack)?,
            other => self.lower_inst_unsupported(other)?,
        }
        Ok(())
    }
}
