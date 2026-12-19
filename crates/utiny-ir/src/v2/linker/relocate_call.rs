use super::*;

use super::imports::ResolvedImportTarget;

pub(super) fn relocate_call(
    inst: &InstructionV2,
    rt: impl Fn(TypeId) -> TypeId,
    fremap: &[usize],
    imp_res: &[ResolvedImportTarget],
    itable_base: usize,
) -> Option<InstructionV2> {
    Some(match inst.clone() {
        InstructionV2::CallDirect { function } => InstructionV2::CallDirect {
            function: fremap[function],
        },
        InstructionV2::CallExtern { import_idx } => InstructionV2::CallDirect {
            function: imp_res[import_idx].global_fn_idx,
        },
        InstructionV2::CallIndirectAt { func_ty, source } => InstructionV2::CallIndirectAt {
            func_ty: rt(func_ty),
            source,
        },
        // W12-A: a variadic call relocates like its fixed-arity twin; the
        // tail count travels with it.
        InstructionV2::CallDirectVariadic { function, tail } => InstructionV2::CallDirectVariadic {
            function: fremap[function],
            tail,
        },
        InstructionV2::CallExternVariadic { import_idx, tail } => {
            InstructionV2::CallDirectVariadic {
                function: imp_res[import_idx].global_fn_idx,
                tail,
            }
        }
        InstructionV2::CallIndirectVariadic {
            func_ty,
            tail,
            source,
        } => InstructionV2::CallIndirectVariadic {
            func_ty: rt(func_ty),
            tail,
            source,
        },
        InstructionV2::MakeClosure {
            func_ty,
            function,
            env_ptr_ty,
        } => InstructionV2::MakeClosure {
            func_ty: rt(func_ty),
            function: fremap[function],
            env_ptr_ty: env_ptr_ty.map(&rt),
        },
        InstructionV2::MakeInterface {
            iface_ty,
            concrete_ty,
            itable_idx,
        } => InstructionV2::MakeInterface {
            iface_ty: rt(iface_ty),
            concrete_ty: rt(concrete_ty),
            itable_idx: itable_idx.map(|i| i + itable_base),
        },
        InstructionV2::WidenInterface {
            src_iface_ty,
            dst_iface_ty,
        } => InstructionV2::WidenInterface {
            src_iface_ty: rt(src_iface_ty),
            dst_iface_ty: rt(dst_iface_ty),
        },
        InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source,
        } => InstructionV2::CallInterfaceAt {
            iface_ty: rt(iface_ty),
            method_idx,
            source,
        },
        InstructionV2::TypeAssertAt {
            src_iface_ty,
            target_ty,
            checked,
            source,
        } => InstructionV2::TypeAssertAt {
            src_iface_ty: rt(src_iface_ty),
            target_ty: rt(target_ty),
            checked,
            source,
        },
        InstructionV2::InterfaceTypeId(ty) => InstructionV2::InterfaceTypeId(rt(ty)),
        _ => return None,
    })
}
