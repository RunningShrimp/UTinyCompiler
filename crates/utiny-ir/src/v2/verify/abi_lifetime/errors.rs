use utiny_core::diagnostic::Diagnostic;

use crate::v2::inst::FunctionIrV2;
use crate::v2::module::ExportFunc;

pub(super) fn lifetime_error(
    exp: &ExportFunc,
    func: &FunctionIrV2,
    index: usize,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-ABI-LIFETIME-ESCAPE",
        format!(
            "public export {:?} returns a pointer to stack storage (ABI-BOUND-06)",
            exp.symbol
        ),
        format!(
            "return a pointer to heap or caller-owned storage instead; the stack allocation in {:?} dies when the function returns",
            func.name
        ),
    );
    diagnostic.stage = "link".to_owned();
    diagnostic.anchor = Some(format!("link:abi:lifetime:{}:{index}", exp.symbol));
    diagnostic
}

pub(super) fn ownership_error(exp: &ExportFunc, func: &FunctionIrV2, via: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-ABI-OWNERSHIP-VIOLATION",
        format!(
            "public export {:?} mixes allocator families: memory is released through {via} (ABI-BOUND-09)",
            exp.symbol
        ),
        format!(
            "keep allocation and release in one allocator family in {:?}: pair malloc/calloc/realloc with free, and utiny_rt_* allocation with the utiny runtime",
            func.name
        ),
    );
    diagnostic.stage = "link".to_owned();
    diagnostic.anchor = Some(format!("link:abi:ownership:{}", exp.symbol));
    diagnostic
}
