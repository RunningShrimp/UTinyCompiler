use super::*;

use crate::query_layers::QueryLayers;

impl<'a> CacheAccess<'a> {
    pub(crate) fn with_jobs(
        cache: &'a Cache,
        input: &'a ProjectInput,
        mode: CacheMode,
        jobs: usize,
        queries: Option<&'a QueryLayers>,
    ) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static GENERATION: AtomicU64 = AtomicU64::new(1);
        let reuse = Reuse {
            jobs: crate::parallel::effective_jobs(jobs),
            ..Default::default()
        };
        Self {
            cache,
            input,
            mode,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            jobs,
            reuse,
            queries,
        }
    }

    pub(crate) fn shared_cache(&self) -> &'a Cache {
        self.cache
    }

    pub(crate) fn mode(&self) -> CacheMode {
        self.mode
    }

    /// P4.2b: the five-layer query engine to consult and publish into, when the
    /// caller owns one.
    pub(crate) fn queries(&self) -> Option<&'a QueryLayers> {
        self.queries
    }

    pub(crate) fn project_input(&self) -> &'a ProjectInput {
        self.input
    }

    pub(crate) fn with_bodies<T, E>(
        &mut self,
        snapshot: &Snapshot,
        analyze: impl FnOnce(&mut dyn LexCache, &mut dyn BodyCache) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut reuse = std::mem::take(&mut self.reuse.bodies);
        let mut bodies = BodyAccess {
            cache: self.cache,
            snapshot,
            mode: self.mode,
            generation: self.generation,
            environment: String::new(),
            pending: BTreeMap::new(),
            reuse: &mut reuse,
        };
        let result = analyze(self, &mut bodies);
        if result.is_ok() {
            bodies.commit();
        }
        self.reuse.bodies = reuse;
        result
    }

    pub(crate) fn with_bodies_v2<T, E>(
        &mut self,
        snapshot: &Snapshot,
        analyze: impl FnOnce(&mut dyn LexCache, &mut dyn BodyCacheV2) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut reuse = std::mem::take(&mut self.reuse.bodies);
        let mut bodies = BodyAccessV2 {
            cache: self.cache,
            snapshot,
            synthetic_digests: BTreeMap::new(),
            mode: self.mode,
            generation: self.generation,
            environment: String::new(),
            pending: BTreeMap::new(),
            reuse: &mut reuse,
        };
        let result = analyze(self, &mut bodies);
        if result.is_ok() {
            bodies.commit();
        }
        self.reuse.bodies = reuse;
        result
    }

    /// Compiler build identity for cache keys; delegates to the shared
    /// `utiny_core::source::compiler_identity` (W5-U, SPEC-INC-001 AC-INC-05).
    pub(super) fn compiler_identity() -> String {
        utiny_core::source::compiler_identity()
    }

    pub(super) fn key(&self, file: &CapturedFile) -> String {
        let bytes = if is_v2_profile(&self.input.manifest.language_profile) {
            serde_json::to_vec(&(
                "utiny.lex.v2",
                env!("CARGO_PKG_VERSION"),
                BUILD_ID,
                Self::compiler_identity(),
                DATA_MODEL_VERSION,
                TYPE_RULES_VERSION,
                NUMERIC_SEMANTICS_VERSION,
                &self.input.manifest.language_profile,
                &self.input.manifest.target,
                &file.logical_path,
                &file.digest,
            ))
            .expect("v2 cache key fields are serializable")
        } else {
            serde_json::to_vec(&(
                "utiny.lex.v1",
                env!("CARGO_PKG_VERSION"),
                BUILD_ID,
                Self::compiler_identity(),
                &self.input.manifest.language_profile,
                &self.input.manifest.target,
                &file.logical_path,
                &file.digest,
            ))
            .expect("cache key fields are serializable")
        };
        digest_bytes(&bytes)[7..].to_owned()
    }

    pub(super) fn record(&mut self, file: &CapturedFile, reason: &'static str, hit: bool) {
        self.reuse.hits += usize::from(hit);
        self.reuse.misses += usize::from(!hit);
        self.reuse.files.push(FileReuse {
            file: file.logical_path.clone(),
            stage: "lex",
            reason,
        });
    }

    pub(super) fn remember(&self, key: String, spans: TokenSpans) {
        let Ok(mut entries) = self.cache.entries.lock() else {
            return;
        };
        entries.insert(
            key,
            MemoryEntry {
                generation: self.generation,
                spans: Arc::new(spans),
            },
        );
        let mut bytes = entries.values().map(memory_size).sum::<u64>();
        while bytes > MAX_TOTAL {
            let Some(key) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.generation)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            bytes -= memory_size(&entries.remove(&key).expect("selected entry exists"));
        }
    }

    pub(super) fn read_disk(
        &self,
        directory: &Path,
        key: &str,
        file: &CapturedFile,
    ) -> Result<TokenSpans, &'static str> {
        let path = directory.join(format!("{key}.json"));
        let mut bytes = Vec::new();
        let opened = File::open(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => "new_key",
            _ => "unreadable_entry",
        })?;
        opened
            .take(MAX_ENTRY as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "unreadable_entry")?;
        if bytes.len() > MAX_ENTRY {
            return Err("invalid_entry");
        }
        let entry: DiskEntry = serde_json::from_slice(&bytes).map_err(|_| "invalid_entry")?;
        let source = std::str::from_utf8(&file.bytes).map_err(|_| "invalid_entry")?;
        let allow_inserted = lookup_profile(&self.input.manifest.language_profile)
            .is_some_and(|desc| desc.allow_inserted_lex_spans);
        if entry.key != key
            || entry.digest != spans_digest(key, &entry.spans)
            || !valid_spans(source, &entry.spans, allow_inserted)
        {
            return Err("invalid_entry");
        }
        Ok(entry.spans)
    }
}

impl BodyAccess<'_> {
    pub(super) fn key(
        &self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> BodyKey {
        let files = &self.snapshot.files;
        let index = files
            .binary_search_by(|item| item.logical_path.as_str().cmp(file))
            .expect("function source is included in the captured snapshot");
        BodyKey {
            environment: self.environment.clone(),
            file: file.to_owned(),
            source: files[index].digest.clone(),
            function: function.to_owned(),
            emit_ir,
            collect_facts,
        }
    }

    pub(super) fn remember(&mut self, key: BodyKey, body: Arc<CachedBody>) {
        if self.pending.len() < MAX_BODIES_PER_SNAPSHOT {
            self.pending.insert(key, body);
        }
    }

    fn commit(self) {
        if self.pending.is_empty() {
            return;
        }
        let Ok(mut baselines) = self.cache.bodies.lock() else {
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
            baselines.push(BodyBaseline {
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
