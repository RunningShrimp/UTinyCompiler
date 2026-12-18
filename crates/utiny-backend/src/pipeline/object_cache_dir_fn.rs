//! I-04 集成棘轮拆分（G8）：`unlinked_module_fn.rs` 合并 N-03/N-04 后超过
//! 300 行，把对象缓存目录的创建移入本文件；经 `use` 保持调用路径不变。

use std::fs;

use utiny_core::diagnostic::DiagnosticResult;

use crate::spi::native_config_error;

use super::native_build_options::NativeBuildOptions;

/// Ensures `<cache_dir>/v4/obj` exists and returns its path.
pub(super) fn object_cache_dir(opts: &NativeBuildOptions) -> DiagnosticResult<std::path::PathBuf> {
    let obj_dir = opts.cache_dir.join("v4").join("obj");
    fs::create_dir_all(&obj_dir).map_err(|e| {
        native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to create object cache dir `{}`: {e}",
                obj_dir.display()
            ),
            "check cache directory permissions",
        )
    })?;
    Ok(obj_dir)
}
