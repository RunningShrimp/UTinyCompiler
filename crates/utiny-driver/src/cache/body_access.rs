use super::*;

impl BodyCache for BodyAccess<'_> {
    fn prepare(&mut self, declaration_environment: &[u8]) {
        if self.mode == CacheMode::Default {
            // W5-U: the declaration environment binds the compiler build
            // identity, so body cache entries from different compiler builds
            // can never collide (SPEC-INC-001 AC-INC-05).
            let mut key_material = CacheAccess::compiler_identity().into_bytes();
            key_material.extend_from_slice(declaration_environment);
            self.environment = digest_bytes(&key_material);
        }
    }

    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBody> {
        let body = if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            let body = self.cache.bodies.lock().ok().and_then(|baselines| {
                baselines
                    .iter()
                    .find_map(|baseline| baseline.entries.get(&key).cloned())
            });
            if let Some(body) = &body {
                self.remember(key, Arc::clone(body));
            }
            body
        } else {
            None
        };
        self.reuse.hits += usize::from(body.is_some());
        self.reuse.misses += usize::from(body.is_none());
        self.reuse.functions.push(FunctionReuse {
            file: file.to_owned(),
            function: function.to_owned(),
            stage: if emit_ir { "lower" } else { "type_check" },
            reason: match (self.mode, body.is_some()) {
                (CacheMode::Full, _) => "forced_full",
                (_, true) => "session_hit",
                _ => "new_key",
            },
        });
        body.as_deref().cloned()
    }

    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBody,
    ) {
        if self.mode == CacheMode::Default {
            self.remember(
                self.key(file, function, emit_ir, collect_facts),
                Arc::new(body),
            );
        }
    }
}

impl BodyAccessV2<'_> {
    fn key(&self, file: &str, function: &str, emit_ir: bool, collect_facts: bool) -> BodyKey {
        let source = if let Some(d) = self.synthetic_digests.get(file) {
            d.clone()
        } else {
            let files = &self.snapshot.files;
            match files.binary_search_by(|item| item.logical_path.as_str().cmp(file)) {
                Ok(index) => files[index].digest.clone(),
                Err(_) => digest_bytes(file.as_bytes()),
            }
        };
        BodyKey {
            environment: self.environment.clone(),
            file: file.to_owned(),
            source,
            function: function.to_owned(),
            emit_ir,
            collect_facts,
        }
    }

    fn remember(&mut self, key: BodyKey, body: Arc<CachedBodyV2>) {
        if self.pending.len() < MAX_BODIES_PER_SNAPSHOT {
            self.pending.insert(key, body);
        }
    }

    pub(super) fn commit(self) {
        if self.pending.is_empty() {
            return;
        }
        let Ok(mut baselines) = self.cache.bodies_v2.lock() else {
            return;
        };
        let baseline = baselines
            .iter_mut()
            .find(|baseline| baseline.snapshot == self.snapshot.id);
        if let Some(baseline) = baseline {
            baseline.generation = baseline.generation.max(self.generation);
            for (key, body) in self.pending {
                if baseline.entries.len() == MAX_BODIES_PER_SNAPSHOT {
                    break;
                }
                baseline.entries.insert(key, body);
            }
        } else {
            baselines.push(BodyBaselineV2 {
                snapshot: self.snapshot.id.clone(),
                generation: self.generation,
                entries: self.pending,
            });
            if baselines.len() > 2 {
                baselines.sort_unstable_by_key(|baseline| baseline.generation);
                baselines.remove(0);
            }
        }
    }
}

impl BodyCacheV2 for BodyAccessV2<'_> {
    fn prepare(&mut self, declaration_environment: &[u8]) {
        if self.mode == CacheMode::Default {
            // W5-U: the declaration environment binds the compiler build
            // identity, so body cache entries from different compiler builds
            // can never collide (SPEC-INC-001 AC-INC-05).
            let mut key_material = CacheAccess::compiler_identity().into_bytes();
            key_material.extend_from_slice(declaration_environment);
            self.environment = digest_bytes(&key_material);
        }
    }

    fn register_synthetic_files(&mut self, files: &[CapturedFile]) {
        for f in files {
            self.synthetic_digests
                .insert(f.logical_path.clone(), f.digest.clone());
        }
    }

    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBodyV2> {
        let mut reason = if self.mode == CacheMode::Full {
            "forced_full"
        } else {
            "new_key"
        };
        let body = if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            let mem_hit = self.cache.bodies_v2.lock().ok().and_then(|baselines| {
                baselines
                    .iter()
                    .find_map(|baseline| baseline.entries.get(&key).cloned())
            });
            if let Some(body) = mem_hit {
                reason = "session_hit";
                self.remember(key, Arc::clone(&body));
                Some(body)
            } else if let Some(disk_body) = self.cache.load_v3_body(&key) {
                reason = "disk_hit";
                let arc = Arc::new(disk_body);
                self.remember(key, Arc::clone(&arc));
                Some(arc)
            } else {
                None
            }
        } else {
            None
        };
        self.reuse.hits += usize::from(body.is_some());
        self.reuse.misses += usize::from(body.is_none());
        self.reuse.functions.push(FunctionReuse {
            file: file.to_owned(),
            function: function.to_owned(),
            stage: if emit_ir { "lower" } else { "type_check" },
            reason,
        });
        body.as_deref().cloned()
    }

    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBodyV2,
    ) {
        if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            self.cache.store_v3_body(&key, &body);
            self.remember(key, Arc::new(body));
        }
    }
}

impl LexCache for CacheAccess<'_> {
    fn load(&mut self, file: &CapturedFile) -> Option<TokenSpans> {
        if self.mode == CacheMode::Full {
            self.record(file, "forced_full", false);
            return None;
        }
        let key = self.key(file);
        let entry = self.cache.entries.lock().ok().and_then(|mut entries| {
            let entry = entries.get_mut(&key)?;
            entry.generation = self.generation;
            Some(Arc::clone(&entry.spans))
        });
        if let Some(spans) = entry {
            self.record(file, "session_hit", true);
            return Some((*spans).clone());
        }
        match self
            .cache
            .directory
            .as_ref()
            .map_or(Err("new_key"), |dir| self.read_disk(dir, &key, file))
        {
            Ok(spans) => {
                self.remember(key, spans.clone());
                self.record(file, "disk_hit", true);
                Some(spans)
            }
            Err(reason) => {
                self.record(file, reason, false);
                None
            }
        }
    }

    fn store(&mut self, file: &CapturedFile, spans: TokenSpans) {
        if self.mode == CacheMode::Full || std::mem::size_of_val(spans.as_slice()) > MAX_ENTRY {
            return;
        }
        let key = self.key(file);
        if let Some(directory) = &self.cache.directory {
            let entry = DiskEntry {
                digest: spans_digest(&key, &spans),
                key: key.clone(),
                spans: spans.clone(),
            };
            if let Ok(encoded) = serde_json::to_vec(&entry) {
                if encoded.len() <= MAX_ENTRY
                    && fs::create_dir_all(directory).is_ok()
                    && publish(&directory.join(format!("{key}.json")), &encoded).is_ok()
                {
                    trim_disk(directory);
                }
            }
        }
        self.remember(key, spans);
    }
}

pub(super) fn memory_size(entry: &MemoryEntry) -> u64 {
    std::mem::size_of_val(entry.spans.as_slice()) as u64 + 128
}

pub(super) fn spans_digest(key: &str, spans: &TokenSpans) -> String {
    digest_bytes(&serde_json::to_vec(&(key, spans)).expect("token spans are serializable"))
}

pub(super) fn valid_spans(source: &str, spans: &TokenSpans, allow_inserted: bool) -> bool {
    let mut previous = 0;
    spans.iter().all(|&(start, end)| {
        if start < previous || (start == end && !allow_inserted) || source.get(start..end).is_none()
        {
            return false;
        }
        previous = end;
        true
    })
}
