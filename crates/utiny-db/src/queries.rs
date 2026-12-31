//! Red-green Salsa tracked queries with Early Cutoff and diagnostic preservation.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::hash::blake3_write_field;

use crate::inputs::{FlagsInput, SourceInput, WorkspaceInput};

/// Cached compilation artifact paired inseparably with all diagnostics (including warnings).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedOutput<T> {
    pub value: Option<T>,
    pub diagnostics: Vec<Diagnostic>,
    pub interface_digest: [u8; 32],
}

impl<T: PartialEq> PartialEq for TrackedOutput<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
            && self.interface_digest == other.interface_digest
            && self.diagnostics == other.diagnostics
    }
}

impl<T: Eq> Eq for TrackedOutput<T> {}

/// Pluggable compiler stage hooks invoked by Salsa tracked queries on cache miss.
pub trait CompilerHooks: Send + Sync {
    fn parse_unit(&self, source: &[u8], closure_digest: [u8; 32]) -> TrackedOutput<Vec<u8>>;
    fn parse_unit_with_path(
        &self,
        _logical_path: &str,
        source: &[u8],
        closure_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>> {
        self.parse_unit(source, closure_digest)
    }
    fn compile_unit_ir(
        &self,
        parsed: &[u8],
        interface_digest: [u8; 32],
        flags_digest: [u8; 32],
    ) -> TrackedOutput<Vec<u8>>;
    fn emit_object(
        &self,
        ir: &[u8],
        interface_digest: [u8; 32],
        target_triple: &str,
    ) -> TrackedOutput<Vec<u8>>;
}

/// Salsa database trait exposing the compiler hooks port.
#[salsa::db]
pub trait Db: salsa::Database {
    fn hooks(&self) -> &dyn CompilerHooks;
}

/// Concrete Salsa incremental database backed by `salsa::Storage`.
#[salsa::db]
#[derive(Clone)]
pub struct CompilationDb {
    storage: salsa::Storage<Self>,
    hooks: Arc<dyn CompilerHooks>,
}

impl CompilationDb {
    pub fn new(hooks: Arc<dyn CompilerHooks>) -> Self {
        Self {
            storage: salsa::Storage::default(),
            hooks,
        }
    }
}

#[salsa::db]
impl salsa::Database for CompilationDb {}

#[salsa::db]
impl Db for CompilationDb {
    fn hooks(&self) -> &dyn CompilerHooks {
        self.hooks.as_ref()
    }
}

/// BLAKE3 digest of a single source file's logical path and bytes.
#[salsa::tracked(returns(copy))]
pub fn source_digest(db: &dyn Db, src: SourceInput) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    blake3_write_field(&mut h, b"utiny.src.v1");
    blake3_write_field(&mut h, src.logical_path(db).as_bytes());
    blake3_write_field(&mut h, src.bytes(db));
    *h.finalize().as_bytes()
}

/// BLAKE3 digest over the sorted header closure plus `-D`, `-I`, and forced includes.
#[salsa::tracked(returns(copy))]
pub fn header_closure_digest(db: &dyn Db, ws: WorkspaceInput) -> [u8; 32] {
    let mut headers: Vec<(&str, &[u8])> = ws
        .headers(db)
        .iter()
        .map(|hdr| (hdr.logical_path(db).as_str(), hdr.bytes(db).as_slice()))
        .collect();
    headers.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let flags = ws.flags(db);
    let mut h = blake3::Hasher::new();
    blake3_write_field(&mut h, b"utiny.hdr_closure.v1");
    for (path, bytes) in headers {
        blake3_write_field(&mut h, path.as_bytes());
        blake3_write_field(&mut h, bytes);
    }
    hash_closure_flags(&mut h, db, flags);
    *h.finalize().as_bytes()
}

fn hash_closure_flags(h: &mut blake3::Hasher, db: &dyn Db, flags: FlagsInput) {
    let mut defines = flags.defines(db).clone();
    defines.sort();
    for (k, v) in defines {
        blake3_write_field(h, b"D");
        blake3_write_field(h, k.as_bytes());
        blake3_write_field(h, v.as_deref().unwrap_or("").as_bytes());
    }
    for inc in flags.include_dirs(db) {
        blake3_write_field(h, b"I");
        blake3_write_field(h, inc.as_bytes());
    }
    for forced in flags.forced_includes(db) {
        blake3_write_field(h, b"FI");
        blake3_write_field(h, forced.as_bytes());
    }
}

/// BLAKE3 digest over a single TU's workspace header closure, the workspace header-path set
/// digest, and `-D`/`-I`/`forced_includes`, never reading `ws.headers` when `deps.headers` is `Some`.
#[salsa::tracked(returns(copy))]
pub fn unit_header_closure_digest(
    db: &dyn Db,
    deps: crate::inputs::UnitHeaderDepsInput,
    ws: WorkspaceInput,
) -> [u8; 32] {
    let Some(hdrs) = deps.headers(db) else {
        let mut h = blake3::Hasher::new();
        blake3_write_field(&mut h, b"utiny.unit_hdr_closure.none.v1");
        h.update(&deps.header_paths_digest(db));
        h.update(&header_closure_digest(db, ws));
        return *h.finalize().as_bytes();
    };
    let mut headers: Vec<(&str, &[u8])> = hdrs
        .iter()
        .map(|hdr| (hdr.logical_path(db).as_str(), hdr.bytes(db).as_slice()))
        .collect();
    headers.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut h = blake3::Hasher::new();
    blake3_write_field(&mut h, b"utiny.unit_hdr_closure.v1");
    h.update(&deps.header_paths_digest(db));
    for (path, bytes) in headers {
        blake3_write_field(&mut h, path.as_bytes());
        blake3_write_field(&mut h, bytes);
    }
    hash_closure_flags(&mut h, db, ws.flags(db));
    *h.finalize().as_bytes()
}

/// BLAKE3 digest over all codegen/target/toolchain flags.
#[salsa::tracked(returns(copy))]
pub fn flags_digest(db: &dyn Db, flags: FlagsInput) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    blake3_write_field(&mut h, b"utiny.flags.v1");
    blake3_write_field(&mut h, flags.profile(db).as_bytes());
    blake3_write_field(&mut h, flags.target_triple(db).as_bytes());
    h.update(&[flags.opt_level(db), u8::from(flags.debug(db))]);
    for san in flags.sanitizers(db) {
        blake3_write_field(&mut h, san.as_bytes());
    }
    blake3_write_field(&mut h, flags.toolchain_fp(db).as_bytes());
    *h.finalize().as_bytes()
}

/// Computes the deterministic BLAKE3 hex unit cache key including dependency interfaces.
#[salsa::tracked]
pub fn unit_cache_key(
    db: &dyn Db,
    src: SourceInput,
    ws: WorkspaceInput,
    dep_ifaces_digest: [u8; 32],
) -> String {
    let mut h = blake3::Hasher::new();
    blake3_write_field(&mut h, b"utiny.unit_key.v1");
    h.update(&source_digest(db, src));
    h.update(&header_closure_digest(db, ws));
    h.update(&flags_digest(db, ws.flags(db)));
    h.update(&dep_ifaces_digest);
    h.finalize().to_hex().to_string()
}

/// Parses a single unit; Salsa caches and early-cuts off when `TrackedOutput` is unchanged.
#[salsa::tracked(returns(clone))]
pub fn parse_unit(db: &dyn Db, src: SourceInput, ws: WorkspaceInput) -> TrackedOutput<Vec<u8>> {
    let closure = header_closure_digest(db, ws);
    db.hooks()
        .parse_unit_with_path(src.logical_path(db), src.bytes(db), closure)
}

/// Parses a single unit scoped strictly to its `UnitHeaderDepsInput` header closure.
#[salsa::tracked(returns(clone))]
pub fn parse_unit_scoped(
    db: &dyn Db,
    src: SourceInput,
    deps: crate::inputs::UnitHeaderDepsInput,
    ws: WorkspaceInput,
) -> TrackedOutput<Vec<u8>> {
    let closure = unit_header_closure_digest(db, deps, ws);
    db.hooks()
        .parse_unit_with_path(src.logical_path(db), src.bytes(db), closure)
}

#[salsa::tracked(returns(copy))]
fn unit_interface_digest(db: &dyn Db, src: SourceInput, ws: WorkspaceInput) -> [u8; 32] {
    parse_unit(db, src, ws).interface_digest
}

/// Interface digest extracted from `parse_unit_scoped` for Early Cutoff.
#[salsa::tracked(returns(copy))]
pub fn unit_interface_digest_scoped(
    db: &dyn Db,
    src: SourceInput,
    deps: crate::inputs::UnitHeaderDepsInput,
    ws: WorkspaceInput,
) -> [u8; 32] {
    parse_unit_scoped(db, src, deps, ws).interface_digest
}

/// Lowers a parsed unit to IR; Early Cutoff skips recomputation when only the
/// non-semantic part of `src` changed and `interface_digest` is unchanged.
#[salsa::tracked(returns(clone))]
pub fn compile_unit_ir(
    db: &dyn Db,
    src: SourceInput,
    ws: WorkspaceInput,
) -> TrackedOutput<Vec<u8>> {
    let iface = unit_interface_digest(db, src, ws);
    let fdig = flags_digest(db, ws.flags(db));
    let parsed = parse_unit(db, src, ws);
    let Some(bytes) = parsed.value else {
        return TrackedOutput {
            value: None,
            diagnostics: parsed.diagnostics,
            interface_digest: iface,
        };
    };
    let mut out = db.hooks().compile_unit_ir(&bytes, iface, fdig);
    let mut diags = parsed.diagnostics;
    diags.extend(out.diagnostics);
    out.diagnostics = diags;
    out
}

/// Lowers a parsed unit to IR scoped strictly to `deps`.
#[salsa::tracked(returns(clone))]
pub fn compile_unit_ir_scoped(
    db: &dyn Db,
    src: SourceInput,
    deps: crate::inputs::UnitHeaderDepsInput,
    ws: WorkspaceInput,
) -> TrackedOutput<Vec<u8>> {
    let iface = unit_interface_digest_scoped(db, src, deps, ws);
    let fdig = flags_digest(db, ws.flags(db));
    let parsed = parse_unit_scoped(db, src, deps, ws);
    let Some(bytes) = parsed.value else {
        return TrackedOutput {
            value: None,
            diagnostics: parsed.diagnostics,
            interface_digest: iface,
        };
    };
    let mut out = db.hooks().compile_unit_ir(&bytes, iface, fdig);
    let mut diags = parsed.diagnostics;
    diags.extend(out.diagnostics);
    out.diagnostics = diags;
    out
}

/// Emits a target object from the compiled unit IR.
#[salsa::tracked(returns(clone))]
pub fn emit_object(db: &dyn Db, src: SourceInput, ws: WorkspaceInput) -> TrackedOutput<Vec<u8>> {
    let iface = unit_interface_digest(db, src, ws);
    let ir_out = compile_unit_ir(db, src, ws);
    let Some(ir_bytes) = ir_out.value else {
        return TrackedOutput {
            value: None,
            diagnostics: ir_out.diagnostics,
            interface_digest: iface,
        };
    };
    let triple = ws.flags(db).target_triple(db);
    let mut out = db.hooks().emit_object(&ir_bytes, iface, triple);
    let mut diags = ir_out.diagnostics;
    diags.extend(out.diagnostics);
    out.diagnostics = diags;
    out
}

/// Emits a target object from the scoped compiled unit IR.
#[salsa::tracked(returns(clone))]
pub fn emit_object_scoped(
    db: &dyn Db,
    src: SourceInput,
    deps: crate::inputs::UnitHeaderDepsInput,
    ws: WorkspaceInput,
) -> TrackedOutput<Vec<u8>> {
    let iface = unit_interface_digest_scoped(db, src, deps, ws);
    let ir_out = compile_unit_ir_scoped(db, src, deps, ws);
    let Some(ir_bytes) = ir_out.value else {
        return TrackedOutput {
            value: None,
            diagnostics: ir_out.diagnostics,
            interface_digest: iface,
        };
    };
    let triple = ws.flags(db).target_triple(db);
    let mut out = db.hooks().emit_object(&ir_bytes, iface, triple);
    let mut diags = ir_out.diagnostics;
    diags.extend(out.diagnostics);
    out.diagnostics = diags;
    out
}
