//! W5-Q (AC-STD-NATIVE-20, 2026-12-18): runtime lowering of the GNU memory
//! builtins for the `c11-native/0.5` freestanding profile. Kernel sources
//! reach these through boot's string.h mappings to
//! `__builtin_memset`/`__builtin_memcpy` (`arch/x86/boot/cpucheck.c:116`,
//! `arch/x86/boot/main.c:39`). A call lowers to the same-named C function:
//! a TU declaration/definition wins, otherwise the builtin prototype types
//! the arguments and the call joins the external-import path via the
//! block-extern placeholder table appended at descent end. No constant
//! folding is added here.

use super::super::c11_result::BlockExternFn;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `__builtin_{memset,memcpy,memmove,memcmp,strlen}` to a call of the
    /// same-named C function. Dispatched from `lower_call` when the builtin
    /// name itself is not declared (a TU-declared `__builtin_memset` keeps
    /// the ordinary call path). `__builtin_strlen` reaches here only with a
    /// non-literal argument (W12-C1); a string-literal one folds earlier.
    pub(super) fn lower_mem_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let Some(c_name) = name.strip_prefix("__builtin_") else {
            unreachable!("lower_call dispatches only __builtin_mem* and __builtin_str* names");
        };
        if c_name == "strcmp"
            && let (Some(Expr::StringLit(a, _)), Some(Expr::StringLit(b, _))) =
                (args.first(), args.get(1))
        {
            let mut i = 0usize;
            let cmp = loop {
                let x = a.get(i).copied().unwrap_or(0);
                let y = b.get(i).copied().unwrap_or(0);
                if x != y {
                    break if x < y { -1 } else { 1 };
                }
                if x == 0 {
                    break 0;
                }
                i += 1;
            };
            return self.lower_expr(&Expr::IntLit(
                C11Type::Int,
                (cmp as i64) as u64,
                span.clone(),
            ));
        }
        let (params, return_type) = match self.symbols.signatures.get(c_name) {
            Some(sig) => (sig.params.clone(), sig.return_type.clone()),
            None => mem_builtin_prototype(c_name),
        };
        if args.len() != params.len() {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                "argument count does not match function declaration",
            );
            err.expected = Some(Box::new(params.len().into()));
            err.actual = Some(Box::new(args.len().into()));
            return Err(err);
        }
        if let Some(&fidx) = self.symbols.indices.get(c_name) {
            self.lower_call_args(args, &params)?;
            if let Some(facts) = self.facts.as_deref_mut() {
                facts.call(self.file, span, self.function, c_name);
            }
            self.emit(InstructionV2::CallDirect { function: fidx });
            return Ok(return_type);
        }
        if let Some(&import_idx) = self.symbols.extern_imports.and_then(|m| m.get(c_name)) {
            self.lower_call_args(args, &params)?;
            if let Some(facts) = self.facts.as_deref_mut() {
                facts.call(self.file, span, self.function, c_name);
            }
            self.emit(InstructionV2::CallExtern { import_idx });
            return Ok(return_type);
        }
        // Never declared in this TU: register the builtin prototype as a
        // placeholder extern import (same appended-imports path as a
        // block-scope `extern` function; the call site emits the placeholder
        // index `extern_map.len() + slot`).
        let source = self.span(span);
        let next_slot = self.env.block_extern_fns.len();
        self.env
            .block_extern_fns
            .entry(c_name.to_owned())
            .or_insert((
                next_slot,
                BlockExternFn {
                    params: params.clone(),
                    return_type: return_type.clone(),
                    is_variadic: false,
                    source,
                },
            ));
        let slot = self
            .env
            .block_extern_fns
            .get(c_name)
            .map_or(next_slot, |(s, _)| *s);
        self.lower_call_args(args, &params)?;
        if let Some(facts) = self.facts.as_deref_mut() {
            facts.call(self.file, span, self.function, c_name);
        }
        let import_idx = self.symbols.extern_imports.map_or(0, |m| m.len()) + slot;
        self.emit(InstructionV2::CallExtern { import_idx });
        Ok(return_type)
    }
}

/// Builtin prototype per the C standard signatures on LP64 (`size_t` =
/// `unsigned long`): `memset`/`memcpy`/`memmove` return `void *`, `memcmp`
/// returns `int`, `strlen` takes `const char *` and returns `unsigned long`.
pub(super) fn mem_builtin_prototype(c_name: &str) -> (Vec<C11Type>, C11Type) {
    let void_ptr = || C11Type::Pointer {
        target: Box::new(C11Type::Void),
        quals: Qualifiers::default(),
    };
    let const_char_ptr = || C11Type::Pointer {
        target: Box::new(C11Type::Char),
        quals: Qualifiers {
            is_const: true,
            ..Qualifiers::default()
        },
    };
    match c_name {
        "memset" => (vec![void_ptr(), C11Type::Int, C11Type::ULong], void_ptr()),
        "memcpy" | "memmove" => (vec![void_ptr(), void_ptr(), C11Type::ULong], void_ptr()),
        "memcmp" => (vec![void_ptr(), void_ptr(), C11Type::ULong], C11Type::Int),
        "strlen" => (vec![const_char_ptr()], C11Type::ULong),
        "strcmp" => (vec![const_char_ptr(), const_char_ptr()], C11Type::Int),
        _ => unreachable!("guarded by lower_call dispatch"),
    }
}
