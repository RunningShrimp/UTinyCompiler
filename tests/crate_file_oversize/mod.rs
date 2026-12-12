//! The registration `TEST-LAYOUT-07` keeps for the files outside the frontend
//! crates that are over the 300-line limit (`docs/tasks.md`, T12).
//!
//! Each entry is the path from the workspace root, the line count the file
//! had when it was registered and the reason. `TEST-LAYOUT-08` holds the
//! table to that: the file must exist with exactly that many lines, the count
//! must be over the limit and the reason must not be empty. So a registered
//! file cannot grow past its registration, any other change in its length has
//! to change the table too, and the table stays sorted by path.
//!
//! Registered on 2026-12-06 for the round that cuts these files (`docs/INSTANCE.md`
//! 第三十八节, item 12). An entry leaves the table with the commit that
//! brings its file within the limit.

/// (path from the workspace root, line cap, why the file is over the limit).
pub const OVERSIZE_FILES: [(&str, usize, &str); 1] = [(
    "crates/utiny-ir/src/v2/inst.rs",
    733,
    "`enum InstructionV2` (405 lines) cannot be cut: it stays registered with its reason; \
         the other 22 items move out (T12). Cap 716→728 on 2026-12-11: route A/C added \
         `VerifiedIrV2::with_program` + `Clone` for the lazy side-table split. Cap \
         728→729 on 2026-12-12: G-B added `CastMode::PtrToInt` (explicit pointer→int cast). \
         Cap 729→733 on 2026-12-12: N-28 added `CastMode::StrToPtr` (string-literal decay)",
)];
