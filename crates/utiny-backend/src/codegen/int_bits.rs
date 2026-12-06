use super::*;

impl<'a> EqGen<'a> {
    pub(super) fn int_bits(&self, ty: TypeId) -> DiagnosticResult<(u8, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((width.bits(), *signed)),
            TypeKind::Bool => Ok((1, false)),
            TypeKind::Enum { underlying, .. } => self.int_bits(*underlying),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "expected integer type",
                "",
            )),
        }
    }

    /// Byte-wise equality of `len` bytes at `*ap` vs `*bp` (offset 0).
    pub(super) fn gen_bytes_eq(
        &mut self,
        ap: &str,
        bp: &str,
        len: u64,
    ) -> DiagnosticResult<String> {
        self.gen_bytes_eq_offset(ap, bp, 0, len)
    }

    /// Byte-wise equality of `len` bytes starting at byte `base_off`.
    pub(super) fn gen_bytes_eq_offset(
        &mut self,
        ap: &str,
        bp: &str,
        base_off: u64,
        len: u64,
    ) -> DiagnosticResult<String> {
        let mut acc: Option<String> = None;
        for i in 0..len {
            let off = base_off + i;
            let eap = self.v();
            self.line(format!("{eap} = getelementptr i8, ptr {ap}, i64 {off}"));
            let ebp = self.v();
            self.line(format!("{ebp} = getelementptr i8, ptr {bp}, i64 {off}"));
            let x = self.v();
            self.line(format!("{x} = load i8, ptr {eap}, align 1"));
            let y = self.v();
            self.line(format!("{y} = load i8, ptr {ebp}, align 1"));
            let e = self.v();
            self.line(format!("{e} = icmp eq i8 {x}, {y}"));
            acc = Some(match acc {
                None => e,
                Some(prev) => {
                    let r = self.v();
                    self.line(format!("{r} = and i1 {prev}, {e}"));
                    r
                }
            });
        }
        match acc {
            Some(r) => Ok(r),
            None => {
                let r = self.v();
                self.line(format!("{r} = icmp eq i1 1, 1"));
                Ok(r)
            }
        }
    }
}

pub(super) fn target_triple_and_datalayout() -> (String, String) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        (
            "arm64-apple-macosx27.0.0".to_owned(),
            "e-m:o-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n32:64-S128-Fn32".to_owned(),
        )
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        (
            "x86_64-unknown-linux-gnu".to_owned(),
            "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
                .to_owned(),
        )
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    {
        ("unknown-unknown-unknown".to_owned(), "e".to_owned())
    }
}

pub(super) fn llvm_name(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '-'))
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
    if bare {
        format!("@{name}")
    } else {
        format!("@\"{}\"", name.replace('\\', "\\\\").replace('"', "\\22"))
    }
}

pub(super) fn escape_llvm_string(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e => out.push(b as char),
            b'"' | b'\\' => out.push_str(&format!("\\{b:02X}")),
            _ => out.push_str(&format!("\\{b:02X}")),
        }
    }
    out
}

pub(super) fn escape_comment(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

pub(super) fn span_of_inst(inst: &InstructionV2) -> Option<&utiny_core::diagnostic::SourceSpan> {
    match inst {
        InstructionV2::IndexArrayAt { source, .. }
        | InstructionV2::SetArrayElemAt { source, .. }
        | InstructionV2::ReadUnionFieldAt { source, .. }
        | InstructionV2::WriteUnionFieldAt { source, .. }
        | InstructionV2::StackAllocAt { source, .. }
        | InstructionV2::HeapAllocAt { source, .. }
        | InstructionV2::HeapFreeAt { source, .. }
        | InstructionV2::LoadPtrAt { source, .. }
        | InstructionV2::StorePtrAt { source, .. }
        | InstructionV2::PtrAddAt { source, .. }
        | InstructionV2::PtrDiffAt { source, .. }
        | InstructionV2::SliceMakeAt { source, .. }
        | InstructionV2::SliceSubAt { source, .. }
        | InstructionV2::SliceGetAt { source, .. }
        | InstructionV2::SliceSetAt { source, .. }
        | InstructionV2::SliceAppendAt { source, .. }
        | InstructionV2::SliceCopyAt { source, .. }
        | InstructionV2::StringIndexAt { source }
        | InstructionV2::StringSliceAt { source }
        | InstructionV2::StringConcatAt { source }
        | InstructionV2::IntOpAt { source, .. }
        | InstructionV2::FloatOpAt { source, .. }
        | InstructionV2::ComplexOpAt { source, .. }
        | InstructionV2::CompareAt { source, .. }
        | InstructionV2::CastAt { source, .. }
        | InstructionV2::CallIndirectAt { source, .. }
        | InstructionV2::BuiltinAt { source, .. } => Some(source),
        _ => None,
    }
}
