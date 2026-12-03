use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::numerics::{canonicalize_f32, canonicalize_f64, truncate_bits};

use super::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use super::vm::{VmValue, zero_value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PtrHandle {
    pub alloc_id: u64,
    pub offset: i64,
    pub generation: u64,
}

impl PtrHandle {
    pub const fn null() -> Self {
        Self {
            alloc_id: 0,
            offset: 0,
            generation: 0,
        }
    }

    pub const fn is_null(self) -> bool {
        self.alloc_id == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocKind {
    StackScope {
        frame_depth: usize,
        scope_depth: usize,
    },
    Heap,
    SliceBacking,
    StringConst,
    ClosureEnv,
    RcBacking,
    RefCellBacking,
}

#[derive(Debug, Clone)]
pub struct Allocation {
    pub alloc_id: u64,
    pub generation: u64,
    pub kind: AllocKind,
    pub readonly: bool,
    pub size: usize,
    pub align: usize,
    pub alive: bool,
    pub bytes: Vec<u8>,
    pub provenance: BTreeMap<usize, PtrHandle>,
    pub func_provenance: BTreeMap<usize, Option<usize>>,
    pub value_provenance: BTreeMap<usize, (usize, VmValue)>,
}

#[derive(Debug)]
pub struct MemoryStore {
    allocs: Vec<Allocation>,
    live_bytes: usize,
    max_bytes: usize,
    next_gen: u64,
}

impl MemoryStore {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            allocs: Vec::new(),
            live_bytes: 0,
            max_bytes,
            next_gen: 1,
        }
    }

    pub fn alloc(
        &mut self,
        size: usize,
        align: usize,
        kind: AllocKind,
        readonly: bool,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let new_live = self.live_bytes.checked_add(size).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-MEMORY-BUDGET",
                "allocation overflows VM memory budget",
                "reduce allocation size or increase max_memory_bytes",
                Some(source),
            )
        })?;
        if new_live > self.max_bytes {
            return Err(Diagnostic::runtime_fault(
                "E-VM-MEMORY-BUDGET",
                format!(
                    "allocation of {size} bytes exceeds max_memory_bytes ({})",
                    self.max_bytes
                ),
                "reduce memory usage or increase max_memory_bytes",
                Some(source),
            ));
        }
        let alloc_id = (self.allocs.len() as u64) + 1;
        let generation = self.next_gen;
        self.next_gen += 1;
        self.live_bytes = new_live;
        self.allocs.push(Allocation {
            alloc_id,
            generation,
            kind,
            readonly,
            size,
            align: align.max(1),
            alive: true,
            bytes: vec![0; size],
            provenance: BTreeMap::new(),
            func_provenance: BTreeMap::new(),
            value_provenance: BTreeMap::new(),
        });
        Ok(PtrHandle {
            alloc_id,
            offset: 0,
            generation,
        })
    }

    pub fn free(&mut self, ptr: PtrHandle, source: &SourceSpan) -> DiagnosticResult<()> {
        if ptr.is_null() {
            return Ok(());
        }
        let alloc = self.get_alloc_mut(ptr.alloc_id).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-DOUBLE-FREE",
                "cannot free invalid pointer handle",
                "pass a live heap pointer returned by allocation",
                Some(source),
            )
        })?;
        if !alloc.alive
            || alloc.generation != ptr.generation
            || alloc.kind != AllocKind::Heap
            || ptr.offset != 0
        {
            return Err(Diagnostic::runtime_fault(
                "E-VM-DOUBLE-FREE",
                "invalid free, double free, or non-heap pointer free",
                "free each heap allocation at most once using its base pointer",
                Some(source),
            ));
        }
        let freed_size = alloc.size;
        alloc.alive = false;
        alloc.bytes.clear();
        alloc.provenance.clear();
        alloc.func_provenance.clear();
        self.live_bytes = self.live_bytes.saturating_sub(freed_size);
        Ok(())
    }

    pub fn release_scope(&mut self, frame_depth: usize, scope_depth: usize) {
        for alloc in &mut self.allocs {
            if alloc.alive
                && alloc.kind
                    == (AllocKind::StackScope {
                        frame_depth,
                        scope_depth,
                    })
            {
                alloc.alive = false;
                self.live_bytes = self.live_bytes.saturating_sub(alloc.size);
            }
        }
    }

    pub fn release_frame(&mut self, frame_depth: usize) {
        for alloc in &mut self.allocs {
            if alloc.alive
                && matches!(
                    alloc.kind,
                    AllocKind::StackScope {
                        frame_depth: fd, ..
                    } if fd == frame_depth
                )
            {
                alloc.alive = false;
                self.live_bytes = self.live_bytes.saturating_sub(alloc.size);
            }
        }
    }

    pub fn mark_readonly(&mut self, ptr: PtrHandle) {
        if let Some(alloc) = self.get_alloc_mut(ptr.alloc_id) {
            alloc.readonly = true;
        }
    }

    pub fn release_alloc(&mut self, alloc_id: u64) {
        if let Some(alloc) = self.get_alloc_mut(alloc_id) {
            if alloc.alive {
                let freed = alloc.size;
                alloc.alive = false;
                alloc.bytes.clear();
                alloc.provenance.clear();
                alloc.func_provenance.clear();
                alloc.value_provenance.clear();
                self.live_bytes = self.live_bytes.saturating_sub(freed);
            }
        }
    }

    pub fn check_live(&self, ptr: PtrHandle, source: &SourceSpan) -> DiagnosticResult<&Allocation> {
        if ptr.is_null() {
            return Err(Diagnostic::runtime_fault(
                "E-VM-NULL-DEREF",
                "null or nil pointer dereference",
                "check pointer for NULL/nil before dereferencing",
                Some(source),
            ));
        }
        let alloc = self.get_alloc(ptr.alloc_id).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-DANGLING-PTR",
                "pointer refers to an unknown allocation",
                "ensure the pointed-to object is still alive",
                Some(source),
            )
        })?;
        if !alloc.alive || alloc.generation != ptr.generation {
            return Err(Diagnostic::runtime_fault(
                "E-VM-DANGLING-PTR",
                "dangling pointer dereference: target lifetime has ended",
                "do not return or dereference pointers to exited stack frames or freed heap objects",
                Some(source),
            ));
        }
        Ok(alloc)
    }

    pub fn check_access(
        &self,
        ptr: PtrHandle,
        len: usize,
        align: usize,
        write: bool,
        source: &SourceSpan,
    ) -> DiagnosticResult<usize> {
        let alloc = self.check_live(ptr, source)?;
        if write && alloc.readonly {
            return Err(Diagnostic::runtime_fault(
                "E-VM-CONST-WRITE",
                "cannot write to const or read-only memory allocation",
                "do not modify const objects or immutable string storage",
                Some(source),
            ));
        }
        if ptr.offset < 0 {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer offset {} is before start of allocation",
                    ptr.offset
                ),
                "keep pointer offsets within [0, allocation_size)",
                Some(source),
            ));
        }
        let off = ptr.offset as usize;
        let end = off.checked_add(len).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                "pointer access size overflows offset",
                "keep pointer access within allocation bounds",
                Some(source),
            )
        })?;
        if end > alloc.size {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer access [{off}..{end}) exceeds allocation size {}",
                    alloc.size
                ),
                "keep pointer dereference within allocated object bounds",
                Some(source),
            ));
        }
        let req_align = align.max(1);
        if off % req_align != 0 {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-ALIGN",
                format!("misaligned pointer access at offset {off} (required align {req_align})"),
                "align pointer offset to the target type alignment",
                Some(source),
            ));
        }
        Ok(off)
    }

    pub fn ptr_add(
        &self,
        ptr: PtrHandle,
        delta_bytes: i64,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let alloc = self.check_live(ptr, source)?;
        let new_off = ptr.offset.checked_add(delta_bytes).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                "pointer arithmetic overflowed 64-bit offset",
                "keep pointer arithmetic within the same allocation",
                Some(source),
            )
        })?;
        // C11 permits forming one-past-the-end pointer (offset == alloc.size)
        if new_off < 0 || (new_off as u64) > (alloc.size as u64) {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-BOUNDS",
                format!(
                    "pointer arithmetic produced offset {new_off} outside [0, {}]",
                    alloc.size
                ),
                "keep pointer arithmetic within allocation bounds (up to one-past-end)",
                Some(source),
            ));
        }
        Ok(PtrHandle {
            alloc_id: ptr.alloc_id,
            offset: new_off,
            generation: ptr.generation,
        })
    }

    pub fn ptr_diff_bytes(
        &self,
        lhs: PtrHandle,
        rhs: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<i64> {
        if lhs.is_null() && rhs.is_null() {
            return Ok(0);
        }
        let _ = self.check_live(lhs, source)?;
        let _ = self.check_live(rhs, source)?;
        if lhs.alloc_id != rhs.alloc_id || lhs.generation != rhs.generation {
            return Err(Diagnostic::runtime_fault(
                "E-VM-PTR-PROVENANCE",
                "pointer subtraction or ordering across distinct allocations is disallowed",
                "only subtract or order pointers belonging to the same array/allocation",
                Some(source),
            ));
        }
        lhs.offset.checked_sub(rhs.offset).ok_or_else(|| {
            Diagnostic::runtime_fault(
                "E-VM-OVERFLOW",
                "pointer difference overflowed ptrdiff_t",
                "subtract pointers within the same bounded object",
                Some(source),
            )
        })
    }

    pub fn read_raw(
        &self,
        ptr: PtrHandle,
        len: usize,
        align: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<&[u8]> {
        let off = self.check_access(ptr, len, align, false, source)?;
        Ok(&self.allocs[(ptr.alloc_id - 1) as usize].bytes[off..off + len])
    }

    pub fn write_raw(
        &mut self,
        ptr: PtrHandle,
        data: &[u8],
        align: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, data.len(), align, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        alloc.bytes[off..off + data.len()].copy_from_slice(data);
        // Clear overwritten provenance entries
        let end = off + data.len();
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= off || k >= end);
        Ok(())
    }

    pub fn read_ptr_handle(
        &self,
        ptr: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<PtrHandle> {
        let off = self.check_access(ptr, 8, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some(&handle) = alloc.provenance.get(&off) {
            return Ok(handle);
        }
        if alloc.bytes[off..off + 8].iter().all(|&b| b == 0) {
            return Ok(PtrHandle::null());
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a pointer from bytes without valid pointer provenance",
            "do not forge pointers from raw integers or union bit-punning",
            Some(source),
        ))
    }

    pub fn write_ptr_handle(
        &mut self,
        ptr: PtrHandle,
        handle: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, 8, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        // Deterministic encoding: alloc_id (zero for null, nonzero deterministic tag otherwise)
        let encoded = if handle.is_null() {
            0_u64.to_le_bytes()
        } else {
            (handle.alloc_id ^ ((handle.offset as u64).rotate_left(17))).to_le_bytes()
        };
        alloc.bytes[off..off + 8].copy_from_slice(&encoded);
        let end = off + 8;
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc.provenance.insert(off, handle);
        Ok(())
    }

    pub fn read_func_ptr(
        &self,
        ptr: PtrHandle,
        source: &SourceSpan,
    ) -> DiagnosticResult<Option<usize>> {
        let off = self.check_access(ptr, 8, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some(&fidx) = alloc.func_provenance.get(&off) {
            return Ok(fidx);
        }
        if alloc.bytes[off..off + 8].iter().all(|&b| b == 0) {
            return Ok(None);
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a function pointer without valid provenance",
            "assign a valid function or NULL to function pointers",
            Some(source),
        ))
    }

    pub fn write_func_ptr(
        &mut self,
        ptr: PtrHandle,
        fidx: Option<usize>,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, 8, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        let tag = fidx.map_or(0_u64, |i| (i as u64) + 1);
        alloc.bytes[off..off + 8].copy_from_slice(&tag.to_le_bytes());
        let end = off + 8;
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc.func_provenance.insert(off, fidx);
        Ok(())
    }

    pub fn copy_within_or_between(
        &mut self,
        dst: PtrHandle,
        src: PtrHandle,
        len: usize,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        if len == 0 {
            return Ok(());
        }
        let src_off = self.check_access(src, len, 1, false, source)?;
        let dst_off = self.check_access(dst, len, 1, true, source)?;
        let src_alloc = &self.allocs[(src.alloc_id - 1) as usize];
        let copied_bytes = src_alloc.bytes[src_off..src_off + len].to_vec();
        let copied_prov: Vec<(usize, PtrHandle)> = src_alloc
            .provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, _)| k + 8 <= src_off + len)
            .map(|(&k, &v)| (k - src_off, v))
            .collect();
        let copied_fprov: Vec<(usize, Option<usize>)> = src_alloc
            .func_provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, _)| k + 8 <= src_off + len)
            .map(|(&k, &v)| (k - src_off, v))
            .collect();
        let copied_vprov: Vec<(usize, (usize, VmValue))> = src_alloc
            .value_provenance
            .range(src_off..src_off + len)
            .filter(|&(&k, (sz, _))| k + *sz <= src_off + len)
            .map(|(&k, v)| (k - src_off, v.clone()))
            .collect();

        let dst_alloc = &mut self.allocs[(dst.alloc_id - 1) as usize];
        dst_alloc.bytes[dst_off..dst_off + len].copy_from_slice(&copied_bytes);
        let dst_end = dst_off + len;
        dst_alloc
            .provenance
            .retain(|&k, _| k + 8 <= dst_off || k >= dst_end);
        dst_alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= dst_off || k >= dst_end);
        dst_alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= dst_off || k >= dst_end);
        for (rel, handle) in copied_prov {
            dst_alloc.provenance.insert(dst_off + rel, handle);
        }
        for (rel, fidx) in copied_fprov {
            dst_alloc.func_provenance.insert(dst_off + rel, fidx);
        }
        for (rel, val) in copied_vprov {
            dst_alloc.value_provenance.insert(dst_off + rel, val);
        }
        Ok(())
    }

    pub fn write_opaque_value(
        &mut self,
        ptr: PtrHandle,
        size: usize,
        val: VmValue,
        source: &SourceSpan,
    ) -> DiagnosticResult<()> {
        let off = self.check_access(ptr, size, 8, true, source)?;
        let alloc = &mut self.allocs[(ptr.alloc_id - 1) as usize];
        let end = off + size;
        for b in &mut alloc.bytes[off..end] {
            *b = 0x5A;
        }
        alloc.provenance.retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .func_provenance
            .retain(|&k, _| k + 8 <= off || k >= end);
        alloc
            .value_provenance
            .retain(|&k, (sz, _)| k + *sz <= off || k >= end);
        alloc.value_provenance.insert(off, (size, val));
        Ok(())
    }

    pub fn read_opaque_value(
        &self,
        ptr: PtrHandle,
        size: usize,
        default_zero: VmValue,
        source: &SourceSpan,
    ) -> DiagnosticResult<VmValue> {
        let off = self.check_access(ptr, size, 8, false, source)?;
        let alloc = &self.allocs[(ptr.alloc_id - 1) as usize];
        if let Some((sz, val)) = alloc.value_provenance.get(&off) {
            if *sz == size {
                return Ok(val.clone());
            }
        }
        if alloc.bytes[off..off + size].iter().all(|&b| b == 0) {
            return Ok(default_zero);
        }
        Err(Diagnostic::runtime_fault(
            "E-VM-PTR-PROVENANCE",
            "attempted to load a reference value without valid provenance",
            "do not forge map/closure/interface handles from raw bytes",
            Some(source),
        ))
    }

    fn get_alloc(&self, alloc_id: u64) -> Option<&Allocation> {
        if alloc_id == 0 {
            return None;
        }
        self.allocs.get((alloc_id - 1) as usize)
    }

    fn get_alloc_mut(&mut self, alloc_id: u64) -> Option<&mut Allocation> {
        if alloc_id == 0 {
            return None;
        }
        self.allocs.get_mut((alloc_id - 1) as usize)
    }
}

/// Serializes any verified `VmValue` into `MemoryStore` at `ptr` using fixed LP64-det LE layout.
pub fn store_value_to_mem(
    table: &TypeTable,
    mem: &mut MemoryStore,
    ptr: PtrHandle,
    ty: TypeId,
    value: &VmValue,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let resolved = table.unwrap_named(ty);
    match (table.get(resolved).expect("verified ty"), value) {
        (TypeKind::Bool, VmValue::Bool { value }) => {
            mem.write_raw(ptr, &[u8::from(*value)], 1, source)
        }
        (TypeKind::Int { width, .. }, VmValue::Int { bits, .. }) => match width {
            IntWidth::I8 => mem.write_raw(ptr, &[*bits as u8], 1, source),
            IntWidth::I16 => mem.write_raw(ptr, &(*bits as u16).to_le_bytes(), 2, source),
            IntWidth::I32 => mem.write_raw(ptr, &(*bits as u32).to_le_bytes(), 4, source),
            IntWidth::I64 => mem.write_raw(ptr, &bits.to_le_bytes(), 8, source),
        },
        (
            TypeKind::Float {
                width: FloatWidth::F32,
            },
            VmValue::Float32 { bits },
        ) => mem.write_raw(ptr, &bits.to_le_bytes(), 4, source),
        (
            TypeKind::Float {
                width: FloatWidth::F64,
            },
            VmValue::Float64 { bits },
        ) => mem.write_raw(ptr, &bits.to_le_bytes(), 8, source),
        (
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
            VmValue::Complex64 { re_bits, im_bits },
        ) => {
            let mut buf = [0_u8; 8];
            buf[0..4].copy_from_slice(&re_bits.to_le_bytes());
            buf[4..8].copy_from_slice(&im_bits.to_le_bytes());
            mem.write_raw(ptr, &buf, 4, source)
        }
        (
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
            VmValue::Complex128 { re_bits, im_bits },
        ) => {
            let mut buf = [0_u8; 16];
            buf[0..8].copy_from_slice(&re_bits.to_le_bytes());
            buf[8..16].copy_from_slice(&im_bits.to_le_bytes());
            mem.write_raw(ptr, &buf, 8, source)
        }
        (TypeKind::Pointer { .. }, VmValue::Pointer { handle }) => {
            mem.write_ptr_handle(ptr, *handle, source)
        }
        (
            TypeKind::Func {
                is_closure: false, ..
            },
            VmValue::FuncPtr { function },
        ) => mem.write_func_ptr(ptr, *function, source),
        (TypeKind::String, VmValue::String { bytes }) => {
            // Store string bytes in an immutable StringConst allocation and store (ptr, len) header
            let sptr = mem.alloc(bytes.len(), 1, AllocKind::StringConst, true, source)?;
            if !bytes.is_empty() {
                // Temporarily fill bytes directly
                if let Some(alloc) = mem.get_alloc_mut(sptr.alloc_id) {
                    alloc.bytes.copy_from_slice(bytes);
                }
            }
            mem.write_ptr_handle(ptr, sptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            mem.write_raw(len_ptr, &(bytes.len() as u64).to_le_bytes(), 8, source)
        }
        (TypeKind::Slice { .. }, VmValue::Slice { data, len, cap, .. }) => {
            mem.write_ptr_handle(ptr, *data, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let cap_ptr = PtrHandle {
                offset: ptr.offset + 16,
                ..ptr
            };
            mem.write_raw(len_ptr, &(*len as u64).to_le_bytes(), 8, source)?;
            mem.write_raw(cap_ptr, &(*cap as u64).to_le_bytes(), 8, source)
        }
        (TypeKind::Array { elem, .. }, VmValue::Array { elems, .. }) => {
            let esize = table.size_of(*elem).unwrap_or(0) as i64;
            for (i, e) in elems.iter().enumerate() {
                let ep = PtrHandle {
                    offset: ptr.offset + (i as i64) * esize,
                    ..ptr
                };
                store_value_to_mem(table, mem, ep, *elem, e, source)?;
            }
            Ok(())
        }
        (TypeKind::Struct { fields, .. }, VmValue::Struct { fields: vals, .. }) => {
            for (fdef, fval) in fields.iter().zip(vals) {
                let fp = PtrHandle {
                    offset: ptr.offset + (fdef.byte_offset as i64),
                    ..ptr
                };
                if let Some(bf) = fdef.bitfield {
                    // Read-modify-write bitfield bits in storage unit
                    let ulen = usize::from(bf.storage_unit_bytes);
                    let up = PtrHandle {
                        offset: ptr.offset + (bf.storage_unit_offset as i64),
                        ..ptr
                    };
                    let mut unit_bytes = mem.read_raw(up, ulen, ulen, source)?.to_vec();
                    let mut unit_val = 0_u64;
                    for (i, &b) in unit_bytes.iter().enumerate() {
                        unit_val |= u64::from(b) << (i * 8);
                    }
                    let raw_bits = match fval {
                        VmValue::Bool { value } => u64::from(*value),
                        VmValue::Int { bits, .. } => *bits,
                        _ => 0,
                    };
                    let mask = if bf.bit_width >= 64 {
                        u64::MAX
                    } else {
                        (1_u64 << bf.bit_width) - 1
                    };
                    unit_val = (unit_val & !(mask << bf.bit_offset))
                        | ((raw_bits & mask) << bf.bit_offset);
                    for (i, b) in unit_bytes.iter_mut().enumerate() {
                        *b = ((unit_val >> (i * 8)) & 0xff) as u8;
                    }
                    mem.write_raw(up, &unit_bytes, ulen, source)?;
                } else {
                    store_value_to_mem(table, mem, fp, fdef.ty, fval, source)?;
                }
            }
            Ok(())
        }
        (
            TypeKind::Func {
                is_closure: true, ..
            },
            VmValue::Closure { .. },
        ) => mem.write_opaque_value(ptr, 8, value.clone(), source),
        (TypeKind::Map { .. }, VmValue::Map { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::Interface { .. }, VmValue::Interface { .. }) => {
            mem.write_opaque_value(ptr, 16, value.clone(), source)
        }
        (TypeKind::Chan { .. }, VmValue::Chan { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::TaggedEnum { .. }, VmValue::TaggedEnum { .. }) => {
            let sz = table.size_of(resolved).unwrap_or(8) as usize;
            mem.write_opaque_value(ptr, sz, value.clone(), source)
        }
        (TypeKind::DynValue, VmValue::Dyn(_)) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::Rc { .. }, VmValue::Rc { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (TypeKind::RefCell { .. }, VmValue::RefCell { .. }) => {
            mem.write_opaque_value(ptr, 8, value.clone(), source)
        }
        (
            TypeKind::Union { size, align, .. },
            VmValue::Union {
                bytes, provenance, ..
            },
        ) => {
            let sz = *size as usize;
            let al = (*align as usize).max(1);
            mem.write_raw(ptr, &bytes[..sz.min(bytes.len())], al, source)?;
            if let Some(handle) = provenance {
                mem.write_ptr_handle(ptr, *handle, source)?;
            }
            Ok(())
        }
        _ => unreachable!("verified value/type mismatch on store_value_to_mem"),
    }
}

/// Deserializes a verified `VmValue` from `MemoryStore` at `ptr` using fixed LP64-det LE layout.
pub fn load_value_from_mem(
    table: &TypeTable,
    mem: &MemoryStore,
    ptr: PtrHandle,
    ty: TypeId,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let resolved = table.unwrap_named(ty);
    match table.get(resolved).expect("verified ty") {
        TypeKind::Bool => {
            let b = mem.read_raw(ptr, 1, 1, source)?[0];
            Ok(VmValue::Bool { value: b != 0 })
        }
        TypeKind::Int { width, signed } => {
            let bits = match width {
                IntWidth::I8 => u64::from(mem.read_raw(ptr, 1, 1, source)?[0]),
                IntWidth::I16 => {
                    let b = mem.read_raw(ptr, 2, 2, source)?;
                    u64::from(u16::from_le_bytes([b[0], b[1]]))
                }
                IntWidth::I32 => {
                    let b = mem.read_raw(ptr, 4, 4, source)?;
                    u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                }
                IntWidth::I64 => {
                    let b = mem.read_raw(ptr, 8, 8, source)?;
                    u64::from_le_bytes(b.try_into().unwrap())
                }
            };
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits,
            })
        }
        TypeKind::Float {
            width: FloatWidth::F32,
        } => {
            let b = mem.read_raw(ptr, 4, 4, source)?;
            let raw = u32::from_le_bytes(b.try_into().unwrap());
            Ok(VmValue::Float32 {
                bits: canonicalize_f32(f32::from_bits(raw)),
            })
        }
        TypeKind::Float {
            width: FloatWidth::F64,
        } => {
            let b = mem.read_raw(ptr, 8, 8, source)?;
            let raw = u64::from_le_bytes(b.try_into().unwrap());
            Ok(VmValue::Float64 {
                bits: canonicalize_f64(f64::from_bits(raw)),
            })
        }
        TypeKind::Complex {
            elem: FloatWidth::F32,
        } => {
            let b = mem.read_raw(ptr, 8, 4, source)?;
            let re = u32::from_le_bytes(b[0..4].try_into().unwrap());
            let im = u32::from_le_bytes(b[4..8].try_into().unwrap());
            Ok(VmValue::Complex64 {
                re_bits: canonicalize_f32(f32::from_bits(re)),
                im_bits: canonicalize_f32(f32::from_bits(im)),
            })
        }
        TypeKind::Complex {
            elem: FloatWidth::F64,
        } => {
            let b = mem.read_raw(ptr, 16, 8, source)?;
            let re = u64::from_le_bytes(b[0..8].try_into().unwrap());
            let im = u64::from_le_bytes(b[8..16].try_into().unwrap());
            Ok(VmValue::Complex128 {
                re_bits: canonicalize_f64(f64::from_bits(re)),
                im_bits: canonicalize_f64(f64::from_bits(im)),
            })
        }
        TypeKind::Pointer { .. } => {
            let handle = mem.read_ptr_handle(ptr, source)?;
            Ok(VmValue::Pointer { handle })
        }
        TypeKind::Func {
            is_closure: false, ..
        } => {
            let function = mem.read_func_ptr(ptr, source)?;
            Ok(VmValue::FuncPtr { function })
        }
        TypeKind::String => {
            let sptr = mem.read_ptr_handle(ptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let lb = mem.read_raw(len_ptr, 8, 8, source)?;
            let len = u64::from_le_bytes(lb.try_into().unwrap()) as usize;
            if len == 0 {
                return Ok(VmValue::String { bytes: Vec::new() });
            }
            let raw = mem.read_raw(sptr, len, 1, source)?;
            Ok(VmValue::String {
                bytes: raw.to_vec(),
            })
        }
        TypeKind::Slice { elem } => {
            let data = mem.read_ptr_handle(ptr, source)?;
            let len_ptr = PtrHandle {
                offset: ptr.offset + 8,
                ..ptr
            };
            let cap_ptr = PtrHandle {
                offset: ptr.offset + 16,
                ..ptr
            };
            let len = u64::from_le_bytes(mem.read_raw(len_ptr, 8, 8, source)?.try_into().unwrap())
                as usize;
            let cap = u64::from_le_bytes(mem.read_raw(cap_ptr, 8, 8, source)?.try_into().unwrap())
                as usize;
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap,
            })
        }
        TypeKind::Array { elem, len } => {
            let esize = table.size_of(*elem).unwrap_or(0) as i64;
            let mut elems = Vec::with_capacity(*len as usize);
            for i in 0..(*len as usize) {
                let ep = PtrHandle {
                    offset: ptr.offset + (i as i64) * esize,
                    ..ptr
                };
                elems.push(load_value_from_mem(table, mem, ep, *elem, source)?);
            }
            Ok(VmValue::Array {
                elem_ty: *elem,
                elems,
            })
        }
        TypeKind::Struct { fields, .. } => {
            let mut vals = Vec::with_capacity(fields.len());
            for fdef in fields {
                if let Some(bf) = fdef.bitfield {
                    let ulen = usize::from(bf.storage_unit_bytes);
                    let up = PtrHandle {
                        offset: ptr.offset + (bf.storage_unit_offset as i64),
                        ..ptr
                    };
                    let unit_bytes = mem.read_raw(up, ulen, ulen, source)?;
                    let mut unit_val = 0_u64;
                    for (i, &b) in unit_bytes.iter().enumerate() {
                        unit_val |= u64::from(b) << (i * 8);
                    }
                    let mask = if bf.bit_width >= 64 {
                        u64::MAX
                    } else {
                        (1_u64 << bf.bit_width) - 1
                    };
                    let mut extracted = (unit_val >> bf.bit_offset) & mask;
                    if bf.signed
                        && bf.bit_width < 64
                        && (extracted & (1_u64 << (bf.bit_width - 1))) != 0
                    {
                        extracted |= !mask;
                    }
                    let resolved_f = table.unwrap_named(fdef.ty);
                    match table.get(resolved_f).expect("verified field ty") {
                        TypeKind::Bool => vals.push(VmValue::Bool {
                            value: (extracted & 1) != 0,
                        }),
                        TypeKind::Int { width, signed } => vals.push(VmValue::Int {
                            width: *width,
                            signed: *signed,
                            bits: truncate_bits(extracted, width.bits()),
                        }),
                        _ => vals.push(zero_value(table, fdef.ty)),
                    }
                } else {
                    let fp = PtrHandle {
                        offset: ptr.offset + (fdef.byte_offset as i64),
                        ..ptr
                    };
                    vals.push(load_value_from_mem(table, mem, fp, fdef.ty, source)?);
                }
            }
            Ok(VmValue::Struct {
                ty: resolved,
                fields: vals,
            })
        }
        TypeKind::Func {
            is_closure: true, ..
        } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Map { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Interface { .. } => {
            mem.read_opaque_value(ptr, 16, zero_value(table, resolved), source)
        }
        TypeKind::Chan { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::TaggedEnum { .. } => {
            let sz = table.size_of(resolved).unwrap_or(8) as usize;
            mem.read_opaque_value(ptr, sz, zero_value(table, resolved), source)
        }
        TypeKind::DynValue => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::Rc { .. } => mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source),
        TypeKind::RefCell { .. } => {
            mem.read_opaque_value(ptr, 8, zero_value(table, resolved), source)
        }
        TypeKind::Union { size, align, .. } => {
            let sz = *size as usize;
            let al = (*align as usize).max(1);
            let bytes = mem.read_raw(ptr, sz, al, source)?.to_vec();
            let off = (ptr.offset) as usize;
            let prov = mem
                .get_alloc(ptr.alloc_id)
                .and_then(|a| a.provenance.get(&off).copied());
            Ok(VmValue::Union {
                ty: resolved,
                bytes,
                provenance: prov,
            })
        }
        TypeKind::Unit | TypeKind::Enum { .. } | TypeKind::Named { .. } => {
            unreachable!("unwrapped non-unit type")
        }
    }
}

/// Encodes a `VmValue` into a standalone little-endian byte buffer (used for C11 `union` byte view).
pub fn encode_union_field(
    table: &TypeTable,
    mem: &mut MemoryStore,
    union_size: usize,
    field_ty: TypeId,
    val: &VmValue,
    source: &SourceSpan,
) -> DiagnosticResult<(Vec<u8>, Option<PtrHandle>)> {
    let tmp = mem.alloc(union_size.max(8), 8, AllocKind::Heap, false, source)?;
    store_value_to_mem(table, mem, tmp, field_ty, val, source)?;
    let alloc = mem.get_alloc(tmp.alloc_id).expect("tmp alloc");
    let bytes = alloc.bytes[..union_size].to_vec();
    let prov = alloc.provenance.get(&0).copied();
    mem.free(tmp, source)?;
    Ok((bytes, prov))
}

/// Decodes a field of `field_ty` from a C11 `union` byte buffer + provenance (enforcing provenance!).
pub fn decode_union_field(
    table: &TypeTable,
    mem: &mut MemoryStore,
    bytes: &[u8],
    provenance: Option<PtrHandle>,
    field_ty: TypeId,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    let sz = bytes.len().max(8);
    let tmp = mem.alloc(sz, 8, AllocKind::Heap, false, source)?;
    if let Some(alloc) = mem.get_alloc_mut(tmp.alloc_id) {
        alloc.bytes[..bytes.len()].copy_from_slice(bytes);
        if let Some(h) = provenance {
            alloc.provenance.insert(0, h);
        }
    }
    let res = load_value_from_mem(table, mem, tmp, field_ty, source);
    let _ = mem.free(tmp, source);
    res
}
