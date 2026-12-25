use super::*;

// ============================================================================
// Fixed deterministic Class IDs for built-in Python types, exceptions & internals
// ============================================================================
pub const CID_OBJECT: u32 = 0;

pub const CID_TYPE: u32 = 1;

pub const CID_BASE_EXCEPTION: u32 = 2;

pub const CID_EXCEPTION: u32 = 3;

pub const CID_VALUE_ERROR: u32 = 4;

pub const CID_TYPE_ERROR: u32 = 5;

pub const CID_KEY_ERROR: u32 = 6;

pub const CID_INDEX_ERROR: u32 = 7;

pub const CID_ZERO_DIV_ERROR: u32 = 8;

pub const CID_ATTR_ERROR: u32 = 9;

pub const CID_STOP_ITERATION: u32 = 10;

pub const CID_RUNTIME_ERROR: u32 = 11;

pub const CID_ASSERTION_ERROR: u32 = 12;

pub const CID_NOT_IMPLEMENTED_ERROR: u32 = 13;

pub const CID_OVERFLOW_ERROR: u32 = 14;

pub const CID_NAME_ERROR: u32 = 15;

pub const CID_UNBOUND_LOCAL_ERROR: u32 = 16;

pub const CID_LOOKUP_ERROR: u32 = 17;

pub const CID_ARITHMETIC_ERROR: u32 = 18;

pub const CID_RECURSION_ERROR: u32 = 19;

pub const CID_IMPORT_ERROR: u32 = 20;

pub const CID_MODULE_NOT_FOUND_ERROR: u32 = 21;

pub const CID_SYNTAX_ERROR: u32 = 22;

pub const CID_JSON_DECODE_ERROR: u32 = 23;

pub const CID_GENERATOR: u32 = 24;

pub const CID_BOUND_METHOD: u32 = 25;

pub const CID_STATIC_METHOD: u32 = 26;

pub const CID_CLASS_METHOD: u32 = 27;

pub const CID_PROPERTY: u32 = 28;

pub const CID_SUPER: u32 = 29;

pub const CID_RANGE: u32 = 30;

pub const CID_SEQ_ITER: u32 = 31;

pub const CID_MODULE: u32 = 32;

pub const CID_SLICE: u32 = 33;

pub const CID_INT: u32 = 34;

pub const CID_FLOAT: u32 = 35;

pub const CID_BOOL: u32 = 36;

pub const CID_COMPLEX: u32 = 37;

pub const CID_STR: u32 = 38;

pub const CID_BYTES: u32 = 39;

pub const CID_LIST: u32 = 40;

pub const CID_TUPLE: u32 = 41;

pub const CID_DICT: u32 = 42;

pub const CID_SET: u32 = 43;

pub const CID_FROZENSET: u32 = 44;

pub const CID_NONE_TYPE: u32 = 45;

pub const CID_NOT_IMPLEMENTED_TYPE: u32 = 46;

pub const CID_ELLIPSIS_TYPE: u32 = 47;

pub const CID_FIRST_USER_CLASS: u32 = 100;

/// Built-in class descriptors `(cid, name, base_cids)` in initialization order.
pub const BUILTIN_CLASSES: &[(u32, &str, &[u32])] = &[
    (CID_OBJECT, "object", &[]),
    (CID_TYPE, "type", &[CID_OBJECT]),
    (CID_BASE_EXCEPTION, "BaseException", &[CID_OBJECT]),
    (CID_EXCEPTION, "Exception", &[CID_BASE_EXCEPTION]),
    (CID_ARITHMETIC_ERROR, "ArithmeticError", &[CID_EXCEPTION]),
    (CID_LOOKUP_ERROR, "LookupError", &[CID_EXCEPTION]),
    (CID_VALUE_ERROR, "ValueError", &[CID_EXCEPTION]),
    (CID_TYPE_ERROR, "TypeError", &[CID_EXCEPTION]),
    (CID_KEY_ERROR, "KeyError", &[CID_LOOKUP_ERROR]),
    (CID_INDEX_ERROR, "IndexError", &[CID_LOOKUP_ERROR]),
    (
        CID_ZERO_DIV_ERROR,
        "ZeroDivisionError",
        &[CID_ARITHMETIC_ERROR],
    ),
    (CID_ATTR_ERROR, "AttributeError", &[CID_EXCEPTION]),
    (CID_STOP_ITERATION, "StopIteration", &[CID_EXCEPTION]),
    (CID_RUNTIME_ERROR, "RuntimeError", &[CID_EXCEPTION]),
    (CID_ASSERTION_ERROR, "AssertionError", &[CID_EXCEPTION]),
    (
        CID_NOT_IMPLEMENTED_ERROR,
        "NotImplementedError",
        &[CID_RUNTIME_ERROR],
    ),
    (CID_OVERFLOW_ERROR, "OverflowError", &[CID_ARITHMETIC_ERROR]),
    (CID_NAME_ERROR, "NameError", &[CID_EXCEPTION]),
    (
        CID_UNBOUND_LOCAL_ERROR,
        "UnboundLocalError",
        &[CID_NAME_ERROR],
    ),
    (CID_RECURSION_ERROR, "RecursionError", &[CID_RUNTIME_ERROR]),
    (CID_IMPORT_ERROR, "ImportError", &[CID_EXCEPTION]),
    (
        CID_MODULE_NOT_FOUND_ERROR,
        "ModuleNotFoundError",
        &[CID_IMPORT_ERROR],
    ),
    (CID_SYNTAX_ERROR, "SyntaxError", &[CID_EXCEPTION]),
    (CID_JSON_DECODE_ERROR, "JSONDecodeError", &[CID_VALUE_ERROR]),
    (CID_GENERATOR, "generator", &[CID_OBJECT]),
    (CID_BOUND_METHOD, "method", &[CID_OBJECT]),
    (CID_STATIC_METHOD, "staticmethod", &[CID_OBJECT]),
    (CID_CLASS_METHOD, "classmethod", &[CID_OBJECT]),
    (CID_PROPERTY, "property", &[CID_OBJECT]),
    (CID_SUPER, "super", &[CID_OBJECT]),
    (CID_RANGE, "range", &[CID_OBJECT]),
    (CID_SEQ_ITER, "iterator", &[CID_OBJECT]),
    (CID_MODULE, "module", &[CID_OBJECT]),
    (CID_SLICE, "slice", &[CID_OBJECT]),
    (CID_INT, "int", &[CID_OBJECT]),
    (CID_BOOL, "bool", &[CID_INT]),
    (CID_FLOAT, "float", &[CID_OBJECT]),
    (CID_COMPLEX, "complex", &[CID_OBJECT]),
    (CID_STR, "str", &[CID_OBJECT]),
    (CID_BYTES, "bytes", &[CID_OBJECT]),
    (CID_LIST, "list", &[CID_OBJECT]),
    (CID_TUPLE, "tuple", &[CID_OBJECT]),
    (CID_DICT, "dict", &[CID_OBJECT]),
    (CID_SET, "set", &[CID_OBJECT]),
    (CID_FROZENSET, "frozenset", &[CID_OBJECT]),
    (CID_NONE_TYPE, "NoneType", &[CID_OBJECT]),
    (
        CID_NOT_IMPLEMENTED_TYPE,
        "NotImplementedType",
        &[CID_OBJECT],
    ),
    (CID_ELLIPSIS_TYPE, "ellipsis", &[CID_OBJECT]),
];

/// Canonical IR v2 type handles shared across the entire Python program.
#[derive(Debug, Clone, Copy)]
pub struct PyIrTypes {
    pub unit: TypeId,
    pub bool_ty: TypeId,
    pub u8_ty: TypeId,
    pub i32_ty: TypeId,
    pub u32_ty: TypeId,
    pub i64_ty: TypeId,
    pub f64_ty: TypeId,
    pub complex128_ty: TypeId,
    pub string_ty: TypeId,
    pub dyn_ty: TypeId,
    pub ptr_dyn_ty: TypeId,
    pub u8_slice_ty: TypeId,
    /// `(args: DynValue, kwargs: DynValue) -> DynValue` non-closure function pointer.
    pub fn_plain_ty: TypeId,
    /// `(args: DynValue, kwargs: DynValue) -> DynValue` closure-capable function pointer.
    pub fn_closure_ty: TypeId,
    /// `(gen_obj: DynValue, send_val: DynValue) -> DynValue` non-closure function pointer.
    pub fn_gen_step_ty: TypeId,
    /// Structured exception packet `{exc: DynValue, display: String}` thrown across the VM.
    pub exc_packet_ty: TypeId,
}

impl PyIrTypes {
    /// Interns a closure environment struct type `{f0: *Dyn, ..., fN: *Dyn}` with `n` cell fields.
    pub fn env_struct_ty(table: &mut TypeTable, n_cells: usize) -> TypeId {
        let dyn_ty = table.intern(TypeKind::DynValue);
        let ptr_dyn = table.intern(TypeKind::Pointer {
            target: dyn_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let fields: Vec<StructFieldDef> = (0..n_cells)
            .map(|i| StructFieldDef {
                name: format!("f{i}"),
                ty: ptr_dyn,
                byte_offset: (i as u64) * 8,
                bitfield: None,
                embedded: false,
            })
            .collect();
        table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "py3/0.1".to_owned(),
                file: "<env>".to_owned(),
                name: format!("py_env_{n_cells}"),
                def_digest: "py3.env.v1".to_owned(),
            },
            fields,
            size: (n_cells as u64) * 8,
            align: 8,
            has_flex_array: false,
            flex_member: None,
        })
    }

    /// Pointer type to a closure environment struct with `n` cell fields.
    pub fn env_ptr_ty(table: &mut TypeTable, n_cells: usize) -> TypeId {
        let st = Self::env_struct_ty(table, n_cells);
        table.intern(TypeKind::Pointer {
            target: st,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        })
    }
}
