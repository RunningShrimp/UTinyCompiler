use utiny_core::diagnostic::DiagnosticResult;

use super::support::type_table_err;
use super::{InterfaceMethodSig, TypeId, TypeKind, TypeTable};

impl TypeTable {
    pub(super) fn visit_pointer(&self, target: TypeId) -> DiagnosticResult<(u64, usize)> {
        if (target.0 as usize) >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "pointer target TypeId is out of bounds",
            ));
        }
        Ok((8, 0))
    }

    pub(super) fn visit_slice(&self, elem: TypeId) -> DiagnosticResult<(u64, usize)> {
        let eidx = elem.0 as usize;
        if eidx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "slice element TypeId is out of bounds",
            ));
        }
        if matches!(self.entries[eidx], TypeKind::Unit) {
            return Err(type_table_err(
                "E-IR-TYPE",
                "slice element type cannot be unit",
            ));
        }
        Ok((24, 0))
    }

    pub(super) fn visit_func(
        &self,
        params: &[TypeId],
        results: &[TypeId],
    ) -> DiagnosticResult<(u64, usize)> {
        for &p in params.iter().chain(results) {
            let pidx = p.0 as usize;
            if pidx >= self.entries.len() {
                return Err(type_table_err(
                    "E-IR-TYPE-ID",
                    "function type parameter/result TypeId out of bounds",
                ));
            }
            if matches!(self.entries[pidx], TypeKind::Unit) {
                return Err(type_table_err(
                    "E-IR-TYPE",
                    "function parameter/result value cannot be unit",
                ));
            }
        }
        Ok((8, 0))
    }

    pub(super) fn visit_map(&self, key: TypeId, value: TypeId) -> DiagnosticResult<(u64, usize)> {
        let kidx = key.0 as usize;
        let vidx = value.0 as usize;
        if kidx >= self.entries.len() || vidx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "map key or value TypeId is out of bounds",
            ));
        }
        if matches!(self.entries[kidx], TypeKind::Unit)
            || matches!(self.entries[vidx], TypeKind::Unit)
        {
            return Err(type_table_err(
                "E-IR-TYPE",
                "map key/value type cannot be unit",
            ));
        }
        Ok((8, 0))
    }

    pub(super) fn visit_interface(
        &self,
        methods: &[InterfaceMethodSig],
    ) -> DiagnosticResult<(u64, usize)> {
        for m in methods {
            for &p in m.params.iter().chain(&m.results) {
                let pidx = p.0 as usize;
                if pidx >= self.entries.len() {
                    return Err(type_table_err(
                        "E-IR-TYPE-ID",
                        "interface method parameter/result TypeId out of bounds",
                    ));
                }
                if matches!(self.entries[pidx], TypeKind::Unit) {
                    return Err(type_table_err(
                        "E-IR-TYPE",
                        "interface method parameter/result cannot be unit",
                    ));
                }
            }
        }
        Ok((16, 0))
    }

    pub(super) fn visit_chan(&self, elem: TypeId) -> DiagnosticResult<(u64, usize)> {
        let eidx = elem.0 as usize;
        if eidx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "channel element TypeId is out of bounds",
            ));
        }
        if matches!(self.entries[eidx], TypeKind::Unit) {
            return Err(type_table_err(
                "E-IR-TYPE",
                "channel element type cannot be unit",
            ));
        }
        Ok((8, 0))
    }

    pub(super) fn visit_rc(&self, elem: TypeId) -> DiagnosticResult<(u64, usize)> {
        let eidx = elem.0 as usize;
        if eidx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "Rc element TypeId is out of bounds",
            ));
        }
        if matches!(self.entries[eidx], TypeKind::Unit) {
            return Err(type_table_err("E-IR-RC", "Rc element type cannot be unit"));
        }
        Ok((8, 0))
    }

    pub(super) fn visit_refcell(&self, elem: TypeId) -> DiagnosticResult<(u64, usize)> {
        let eidx = elem.0 as usize;
        if eidx >= self.entries.len() {
            return Err(type_table_err(
                "E-IR-TYPE-ID",
                "RefCell element TypeId is out of bounds",
            ));
        }
        if matches!(self.entries[eidx], TypeKind::Unit) {
            return Err(type_table_err(
                "E-IR-REFCELL",
                "RefCell element type cannot be unit",
            ));
        }
        Ok((8, 0))
    }
}
