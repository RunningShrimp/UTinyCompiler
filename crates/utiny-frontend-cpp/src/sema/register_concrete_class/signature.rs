use super::*;
use crate::ast::{ClassDecl, FuncDecl, FuncName, OpKind};
use crate::sema::Sema;
use crate::types::CppType;

/// The resolved signature pieces for one class method, shared by the method
/// collector and the vtable resolver.
pub(super) struct MethodSig {
    pub(super) mname: String,
    pub(super) op_kind: Option<OpKind>,
    pub(super) is_ctor: bool,
    pub(super) is_dtor: bool,
    pub(super) param_types: Vec<CppType>,
    pub(super) min_args: usize,
    pub(super) ret_type: CppType,
    pub(super) mangled: String,
    pub(super) display_sig: String,
}

impl<'a> Sema<'a> {
    /// Resolves the method name, parameter types, return type, mangled name and
    /// display signature for one member function declaration.
    pub(super) fn class_method_signature(
        &mut self,
        cd: &ClassDecl,
        qname: &str,
        func: &FuncDecl,
    ) -> MethodSig {
        let (mname, op_kind, is_ctor, is_dtor) = match &func.name {
            FuncName::Ident(n) => (n.clone(), None, false, false),
            FuncName::Constructor(_) => ("__ctor".to_owned(), None, true, false),
            FuncName::Destructor(_) => ("__dtor".to_owned(), None, false, true),
            FuncName::Operator(op) => (format!("operator{op:?}"), Some(*op), false, false),
            FuncName::Conversion(ty) => {
                let rt = self.resolve_type(ty);
                (format!("operator {}", rt.display()), None, false, false)
            }
        };

        let mut param_types = Vec::with_capacity(func.params.len());
        let mut min_args = 0;
        for (idx, p) in func.params.iter().enumerate() {
            // Substitute class-template parameters (C=during instance registration)
            // so MethodInfo.params and the mangled name carry concrete types — the
            // body recheck substitutes too, but the LOWERER reads these slots.
            let mut ty = self.resolve_type(&p.ty);
            ty = crate::check::substitute_tparam(&ty, &self.current_tsubst);
            param_types.push(ty);
            if p.default.is_none() {
                min_args = idx + 1;
            }
        }
        let ret_type = if is_ctor || is_dtor {
            CppType::Void
        } else {
            func.return_type
                .as_ref()
                .map(|t| {
                    let mut rt = self.resolve_type(t);
                    rt = crate::check::substitute_tparam(&rt, &self.current_tsubst);
                    rt
                })
                .unwrap_or(CppType::Void)
        };
        let full_mname = format!("{qname}::{mname}");
        let mangled = mangle_function(
            &full_mname,
            &param_types,
            func.is_const,
            false,
            false,
            self.file,
        );
        let ps_disp: Vec<String> = param_types.iter().map(CppType::display).collect();
        let display_sig = if is_ctor {
            format!("{}({})", cd.name, ps_disp.join(", "))
        } else if is_dtor {
            format!("~{}()", cd.name)
        } else {
            format!(
                "{} {}::{}({}){}",
                ret_type.display(),
                cd.name,
                mname,
                ps_disp.join(", "),
                if func.is_const { " const" } else { "" }
            )
        };
        MethodSig {
            mname,
            op_kind,
            is_ctor,
            is_dtor,
            param_types,
            min_args,
            ret_type,
            mangled,
            display_sig,
        }
    }
}
