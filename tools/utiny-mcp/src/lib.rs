//! utiny-mcp 薄壳的纯函数面：输出截断与 CLI 二进制定位（T24 · OPT-11）。

pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// 将子进程输出钳制在 `MAX_OUTPUT_BYTES` 内；超限时追加 `[truncated]` 标记。
pub fn truncate_output(output: &str) -> (String, bool) {
    if output.len() <= MAX_OUTPUT_BYTES {
        return (output.to_owned(), false);
    }
    let mut end = MAX_OUTPUT_BYTES;
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    (
        format!("{}[truncated {} bytes]", &output[..end], output.len() - end),
        true,
    )
}
