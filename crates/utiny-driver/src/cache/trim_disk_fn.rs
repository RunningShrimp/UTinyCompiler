use super::*;

pub(super) fn trim_disk(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let key = name.to_str()?.strip_suffix(".json")?;
            if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (metadata.modified().ok(), entry.path(), metadata.len()))
        })
        .collect::<Vec<_>>();
    let mut total = files.iter().map(|(_, _, size)| size).sum::<u64>();
    if total <= MAX_TOTAL {
        return;
    }
    files.sort_unstable();
    for (_, path, size) in files {
        if total <= MAX_TOTAL {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

impl Cache {
    pub(crate) fn v3_module_key(
        &self,
        profile: &str,
        target: &str,
        logical_path: &str,
        key_material: &[u8],
    ) -> String {
        let material_digest = digest_bytes(key_material);
        let bytes = serde_json::to_vec(&(
            "utiny.mod.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            // W5-U (AC-INC-05): bind the compiler build identity.
            CacheAccess::compiler_identity(),
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            profile,
            target,
            logical_path,
            material_digest,
        ))
        .expect("v3 module key serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    /// Visits every verified module retained by the cache in deterministic
    /// (module id) order; used by `Session::check_miri` (P5.1d).
    pub(crate) fn for_each_verified_module_v2(&self, mut visit: impl FnMut(&VerifiedModuleIrV2)) {
        if let Ok(mods) = self.modules_v3.lock() {
            for (module, _) in mods.values() {
                visit(module);
            }
        }
    }

    pub(crate) fn load_v3_module(
        &self,
        key: &str,
    ) -> Option<(VerifiedModuleIrV2, Vec<Diagnostic>, &'static str)> {
        if let Ok(mods) = self.modules_v3.lock() {
            if let Some((m, warnings)) = mods.get(key) {
                return Some((m.clone(), warnings.clone(), "session_hit"));
            }
        }
        let dir = self.directory.as_ref()?;
        let path = dir.join("v3").join("mod").join(format!("{key}.utmod"));
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(MAX_ENTRY as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_ENTRY {
            return None;
        }
        let vmod = ModuleArtifact::decode_and_verify(&bytes).ok()?;
        let warn_path = dir.join("v3").join("mod").join(format!("{key}.warn.json"));
        let warnings: Vec<Diagnostic> = if warn_path.is_file() {
            let mut wb = Vec::new();
            let wf = File::open(&warn_path).ok()?;
            wf.take(4 * 1024 * 1024).read_to_end(&mut wb).ok()?;
            serde_json::from_slice(&wb).ok()?
        } else {
            Vec::new()
        };
        if let Ok(mut mods) = self.modules_v3.lock() {
            mods.insert(key.to_owned(), (vmod.clone(), warnings.clone()));
        }
        Some((vmod, warnings, "disk_hit"))
    }

    pub(crate) fn store_v3_module(
        &self,
        key: &str,
        vmod: &VerifiedModuleIrV2,
        warnings: &[Diagnostic],
    ) {
        if let Ok(mut mods) = self.modules_v3.lock() {
            mods.insert(key.to_owned(), (vmod.clone(), warnings.to_vec()));
        }
        let Some(dir) = &self.directory else {
            return;
        };
        let artifact = ModuleArtifact::from_verified(vmod);
        let Ok(encoded) = artifact.encode() else {
            return;
        };
        if encoded.len() > MAX_ENTRY {
            return;
        }
        let mod_dir = dir.join("v3").join("mod");
        if fs::create_dir_all(&mod_dir).is_ok() {
            let _ = publish(&mod_dir.join(format!("{key}.utmod")), &encoded);
            let warn_path = mod_dir.join(format!("{key}.warn.json"));
            if warnings.is_empty() {
                let _ = fs::remove_file(&warn_path);
            } else if let Ok(wb) = serde_json::to_vec(warnings) {
                let _ = publish(&warn_path, &wb);
            }
        }
    }

    fn v3_iface_key(profile: &str, module_id: &str) -> String {
        let bytes = serde_json::to_vec(&(
            "utiny.iface.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            // W5-U (AC-INC-05): bind the compiler build identity.
            CacheAccess::compiler_identity(),
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            profile,
            module_id,
        ))
        .expect("v3 iface key serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    pub(crate) fn load_v3_interface(
        &self,
        profile: &str,
        module_id: &str,
    ) -> Option<InterfaceRecord> {
        let key = Self::v3_iface_key(profile, module_id);
        if let Ok(map) = self.ifaces_v3.lock() {
            if let Some(rec) = map.get(&key) {
                return Some(rec.clone());
            }
        }
        let dir = self.directory.as_ref()?;
        let path = dir.join("v3").join("iface").join(format!("{key}.json"));
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
        let rec: InterfaceRecord = serde_json::from_slice(&bytes).ok()?;
        let expected =
            iface_record_digest(&rec.module_id, &rec.source_digest, &rec.interface_digest);
        if rec.module_id != module_id || rec.digest != expected {
            return None;
        }
        if let Ok(mut map) = self.ifaces_v3.lock() {
            map.insert(key, rec.clone());
        }
        Some(rec)
    }

    pub(crate) fn store_v3_interface(
        &self,
        profile: &str,
        module_id: &str,
        source_digest: &str,
        interface_digest: &str,
    ) {
        let key = Self::v3_iface_key(profile, module_id);
        let rec = InterfaceRecord {
            module_id: module_id.to_owned(),
            source_digest: source_digest.to_owned(),
            interface_digest: interface_digest.to_owned(),
            digest: iface_record_digest(module_id, source_digest, interface_digest),
        };
        if let Ok(mut map) = self.ifaces_v3.lock() {
            map.insert(key.clone(), rec.clone());
        }
        let Some(dir) = &self.directory else {
            return;
        };
        let Ok(encoded) = serde_json::to_vec(&rec) else {
            return;
        };
        let iface_dir = dir.join("v3").join("iface");
        if fs::create_dir_all(&iface_dir).is_ok() {
            let _ = publish(&iface_dir.join(format!("{key}.json")), &encoded);
        }
    }

    fn v3_body_key(key: &BodyKey) -> String {
        let bytes = serde_json::to_vec(&(
            "utiny.body.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            // W5-U (AC-INC-05): bind the compiler build identity.
            CacheAccess::compiler_identity(),
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            &key.environment,
            &key.file,
            &key.source,
            &key.function,
            key.emit_ir,
            key.collect_facts,
        ))
        .expect("v3 body key serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    pub(super) fn load_v3_body(&self, key: &BodyKey) -> Option<CachedBodyV2> {
        let dir = self.directory.as_ref()?;
        let hash = Self::v3_body_key(key);
        let path = dir.join("v3").join("body").join(format!("{hash}.json"));
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(MAX_ENTRY as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_ENTRY {
            return None;
        }
        let entry: DiskBodyEntryV2 = serde_json::from_slice(&bytes).ok()?;
        let body_bytes = serde_json::to_vec(&entry.body).ok()?;
        let expected = digest_bytes(&serde_json::to_vec(&(&hash, &body_bytes)).ok()?);
        if entry.key != hash || entry.digest != expected {
            return None;
        }
        Some(entry.body)
    }

    pub(super) fn store_v3_body(&self, key: &BodyKey, body: &CachedBodyV2) {
        let Some(dir) = &self.directory else {
            return;
        };
        let hash = Self::v3_body_key(key);
        let Ok(body_bytes) = serde_json::to_vec(body) else {
            return;
        };
        let Ok(digest_input) = serde_json::to_vec(&(&hash, &body_bytes)) else {
            return;
        };
        let entry = DiskBodyEntryV2 {
            key: hash.clone(),
            digest: digest_bytes(&digest_input),
            body: body.clone(),
        };
        let Ok(encoded) = serde_json::to_vec(&entry) else {
            return;
        };
        if encoded.len() > MAX_ENTRY {
            return;
        }
        let body_dir = dir.join("v3").join("body");
        if fs::create_dir_all(&body_dir).is_ok() {
            let _ = publish(&body_dir.join(format!("{hash}.json")), &encoded);
        }
    }

    pub(crate) fn enforce_v3_quota(&self) {
        let Some(dir) = &self.directory else {
            return;
        };
        trim_v3_disk(&dir.join("v3"), self.max_bytes);
    }
}

pub(super) fn iface_record_digest(
    module_id: &str,
    source_digest: &str,
    interface_digest: &str,
) -> String {
    let bytes = serde_json::to_vec(&(module_id, source_digest, interface_digest))
        .expect("iface record fields serializable");
    digest_bytes(&bytes)
}
