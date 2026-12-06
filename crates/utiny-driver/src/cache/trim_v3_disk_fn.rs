use super::*;

pub(super) fn trim_v3_disk(v3_root: &Path, max_bytes: u64) {
    let mut files = Vec::new();
    for sub in ["mod", "iface", "body", "lex", "lib"] {
        let dir = v3_root.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                let rel = format!("{sub}/{}", entry.file_name().to_string_lossy());
                files.push((meta.modified().ok(), rel, path, meta.len()));
            }
        }
    }
    let mut total: u64 = files.iter().map(|(_, _, _, sz)| *sz).sum();
    if total <= max_bytes {
        return;
    }
    let target = if max_bytes > 16 * 1024 {
        max_bytes * 9 / 10
    } else {
        max_bytes
    };
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, _, path, size) in files {
        if total <= target {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}
