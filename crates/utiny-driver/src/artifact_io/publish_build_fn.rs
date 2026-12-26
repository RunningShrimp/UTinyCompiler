use super::*;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn read_project(path: &Path) -> DiagnosticResult<ProjectInput> {
    ensure_builtin_registered();
    let bytes =
        fs::read(path).map_err(|error| file_error("E-MANIFEST-READ", "read", path, error))?;
    if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
        if val
            .get("language_profile")
            .and_then(Value::as_str)
            .is_some_and(utiny_frontends::profiles::is_v3_profile)
        {
            return ProjectInput::from_manifest_file(path);
        }
    }
    if let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) {
        return Ok(ProjectInput::from_manifest(
            parent_directory(path).to_owned(),
            manifest,
        ));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| {
        Diagnostic::project_config(
            "E-MANIFEST-DECODE",
            format!("invalid manifest {}: {error}", path.display()),
            "provide a JSON manifest with language_profile, target and files fields",
        )
    })?;
    Ok(ProjectInput::from_manifest(
        parent_directory(path).to_owned(),
        manifest,
    ))
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (temp_path, mut file) = loop {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_path =
            parent_directory(path).join(format!(".utiny-{}-{sequence}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp_path, path));
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    result
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn file_error(code: &str, operation: &str, path: &Path, error: io::Error) -> Box<Diagnostic> {
    Diagnostic::project_config(
        code,
        format!("cannot {operation} {}: {error}", path.display()),
        "check the path and file permissions",
    )
}
