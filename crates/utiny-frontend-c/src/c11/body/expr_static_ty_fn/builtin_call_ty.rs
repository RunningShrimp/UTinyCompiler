//! Result types of calls for the static typer: a declared function's return
//! type, the pointed-to return type of a call through a function pointer,
//! and the return types of the signature-less builtins of the native
//! profile — the rules `lower_call` lowers them by (W9-J7).
use super::super::lower_mem_call_fn::mem_builtin_prototype;
use super::*;
use crate::c11::CStandardMode;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Result type of a call; `None` when the callee has no type, which for
    /// a name means it is undeclared (W9-J7 — before, every untyped callee
    /// silently made `sizeof(f())` 4).
    pub(super) fn call_static_ty(&mut self, callee: &Expr, args: &[Expr]) -> Option<C11Type> {
        let callee_ty = match callee {
            Expr::Var(name, _) => match self.find_local(name) {
                Some(l) => Some(l.ty),
                // A declared function keeps its signature; a signature-less
                // builtin is typed by its own rule.
                None => self
                    .env
                    .fn_signatures
                    .get(name)
                    .cloned()
                    .or_else(|| self.builtin_call_static_ty(name, args)),
            },
            // `(*fp)(...)`: the function designator keeps the pointer type.
            Expr::Deref(inner, _) => self.expr_static_ty(inner),
            other => self.expr_static_ty(other),
        }?;
        Some(match callee_ty {
            C11Type::FuncPtr { return_type, .. } => *return_type,
            C11Type::Pointer { target, .. } => match *target {
                C11Type::FuncPtr { return_type, .. } => *return_type,
                // Called through a non-function pointer: the historic int.
                _ => C11Type::Int,
            },
            ty => ty,
        })
    }

    /// Type of a call of `name` when the name is not declared: the GNU
    /// builtins `lower_call` accepts without a signature, `None` for every
    /// other name.
    fn builtin_call_static_ty(&self, name: &str, _args: &[Expr]) -> Option<C11Type> {
        if self.env.mode != CStandardMode::C11Native {
            return None;
        }
        match name {
            // Declared `long __builtin_expect(long, long)`: the value of the
            // first argument, the type `long` (clang 21.1.8:
            // `sizeof(__builtin_expect(int_var, 1))` is 8).
            "__builtin_expect" => Some(C11Type::Long),
            "__builtin_unreachable" => Some(C11Type::Void),
            "__builtin_frame_address"
            | "__builtin_return_address"
            | "__builtin_extract_return_addr" => Some(C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            }),
            "__builtin_prefetch" => Some(C11Type::Void),
            "__builtin_bswap16" => Some(C11Type::UShort),
            "__builtin_bswap32" => Some(C11Type::UInt),
            "__builtin_bswap64" => Some(C11Type::ULong),
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow" => {
                Some(C11Type::Bool)
            }
            "__builtin_clz"
            | "__builtin_clzl"
            | "__builtin_clzll"
            | "__builtin_ctz"
            | "__builtin_ctzl"
            | "__builtin_ctzll"
            | "__builtin_ffs"
            | "__builtin_ffsl"
            | "__builtin_ffsll"
            | "__builtin_popcount"
            | "__builtin_popcountl"
            | "__builtin_popcountll"
            | "__builtin_parity"
            | "__builtin_parityl"
            | "__builtin_parityll"
            | "__builtin_clrsb"
            | "__builtin_clrsbl"
            | "__builtin_clrsbll"
            | "__builtin_abs" => Some(C11Type::Int),
            // The memory builtins call the same-named C function: its
            // declared return type, else the builtin prototype.
            "__builtin_memset" | "__builtin_memcpy" | "__builtin_memmove" | "__builtin_memcmp"
            | "__builtin_strcmp" => {
                let c_name = &name["__builtin_".len()..];
                Some(match self.symbols.signatures.get(c_name) {
                    Some(sig) => sig.return_type.clone(),
                    None => mem_builtin_prototype(c_name).1,
                })
            }
            _ => None,
        }
    }
}
