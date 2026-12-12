//! Diagnostic harness: dump the preprocessed expansion of `<stdio.h>` for the
//! cpp20 lane. The binder reports `undeclared type name 'FILE'` when FILE is
//! declared inside the virtual header while the identical declarations bind
//! when written directly in the TU — this test prints the expanded text so the
//! divergence point is visible.

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticLimits;
use utiny_frontend_cpreproc::{CStandardMode, preprocess_unit_bag_with_mode};
use utiny_stdlib::cpp20_stdlib::virtual_cpp20_headers;

#[test]
fn stdio_header_expansion_contains_file_typedef() {
    let header_map = virtual_cpp20_headers();
    let src = "#include <stdio.h>\nFILE* g = 0;\nint main(){ return 0; }\n";
    let (unit_opt, _bag) = preprocess_unit_bag_with_mode(
        "src/main.cpp",
        src,
        &header_map,
        &[],
        &BTreeMap::new(),
        CStandardMode::C23,
        DiagnosticLimits::default(),
    );
    let unit = unit_opt.expect("preprocess must succeed");
    let expanded = &unit.expanded;
    println!("==== expanded ====\n{expanded}\n==== end ====");
    assert!(
        expanded.contains("typedef struct _IO_FILE FILE"),
        "virtual <stdio.h> expansion lost the FILE typedef:\n{expanded}"
    );
}
