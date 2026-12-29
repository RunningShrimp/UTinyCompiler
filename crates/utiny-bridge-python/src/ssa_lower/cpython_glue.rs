//! C-ABI wrappers, CPython 3.12 extension module glue, and standalone embedded
//! Python executable builder.

use serde_json::Value;
use utiny_base::diagnostic::SourceSpan;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::{
    BinOp, BlockId, CallingConv, FuncBuilder, FuncId, GepIndex, GlobalData, GlobalId, GlobalInit,
    ICmpPred, Inst, Linkage, SsaFunction, SsaModule, SsaModuleBuilder, SsaModuleData, SsaType,
    SsaTypeTable, SymbolRef, Term, TypeId, ValueId, Verified, verify_ssa,
};

use crate::normalize_slash;

use super::{
    AotLowerer, ERR_OVERFLOW, ERR_ZERO_DIV, FnDef, METH_VARARGS, PYTHON_API_VERSION, ScalarTy,
    declare_ext_fn,
};

fn emit_const_int(fb: &mut FuncBuilder, bb: BlockId, ty: TypeId, value: u128) -> ValueId {
    fb.emit(bb, ty, Inst::ConstInt { ty, value })
}

fn emit_global_addr(fb: &mut FuncBuilder, bb: BlockId, gid: GlobalId) -> ValueId {
    fb.emit(
        bb,
        SsaTypeTable::PTR,
        Inst::ConstAddr {
            sym: SymbolRef::Global(gid),
        },
    )
}

fn emit_load(fb: &mut FuncBuilder, bb: BlockId, ptr: ValueId, ty: TypeId, align: u32) -> ValueId {
    fb.emit(
        bb,
        ty,
        Inst::Load {
            ptr,
            ty,
            align,
            volatile: false,
            atomic: None,
        },
    )
}

fn emit_store(fb: &mut FuncBuilder, bb: BlockId, ptr: ValueId, val: ValueId, align: u32) {
    fb.emit(
        bb,
        SsaTypeTable::VOID,
        Inst::Store {
            ptr,
            val,
            align,
            volatile: false,
            atomic: None,
        },
    );
}

fn emit_icmp(
    fb: &mut FuncBuilder,
    bb: BlockId,
    pred: ICmpPred,
    lhs: ValueId,
    rhs: ValueId,
) -> ValueId {
    fb.emit(bb, SsaTypeTable::I1, Inst::ICmp { pred, lhs, rhs })
}

fn emit_call(
    fb: &mut FuncBuilder,
    bb: BlockId,
    ret_ty: TypeId,
    callee: FuncId,
    args: Vec<ValueId>,
) -> ValueId {
    fb.emit(bb, ret_ty, Inst::Call { callee, args })
}

fn alloc_zero_err_slot(fb: &mut FuncBuilder, bb: BlockId) -> ValueId {
    let slot = fb.alloca(bb, SsaTypeTable::I32, 4);
    let zero = emit_const_int(fb, bb, SsaTypeTable::I32, 0);
    emit_store(fb, bb, slot, zero, 4);
    slot
}

fn finish_single_func(mut b: SsaModuleBuilder, fb: FuncBuilder) -> SsaFunction {
    b.finish_function(fb);
    b.finish()
        .into_data()
        .functions
        .iter()
        .next()
        .unwrap()
        .1
        .clone()
}

fn add_nul_cstr_global(b: &mut SsaModuleBuilder, name: &str, text: &str) -> GlobalId {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    let arr_ty = b.intern_type(SsaType::Array {
        elem: SsaTypeTable::I8,
        len: bytes.len() as u64,
    });
    b.add_global(GlobalData {
        name: name.to_owned(),
        ty: arr_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 1,
        section: None,
        init: GlobalInit::Bytes(bytes),
        span: None,
    })
}

struct EmbedArgCtx {
    argv_list: ValueId,
    null_ptr: ValueId,
    zero_i32: ValueId,
    err_bb: BlockId,
    py_decode_fs: FuncId,
    py_list_append: FuncId,
    py_decref: FuncId,
}

impl EmbedArgCtx {
    fn emit_decode_and_append(
        &self,
        fb: &mut FuncBuilder,
        decode_bb: BlockId,
        append_bb: BlockId,
        next_bb: BlockId,
        cstr: ValueId,
    ) {
        let py_s = emit_call(
            fb,
            decode_bb,
            SsaTypeTable::PTR,
            self.py_decode_fs,
            vec![cstr],
        );
        let s_ok = emit_icmp(fb, decode_bb, ICmpPred::Ne, py_s, self.null_ptr);
        fb.terminate(
            decode_bb,
            Term::CondBr {
                cond: s_ok,
                then_bb: append_bb,
                else_bb: self.err_bb,
            },
        );

        let arc = emit_call(
            fb,
            append_bb,
            SsaTypeTable::I32,
            self.py_list_append,
            vec![self.argv_list, py_s],
        );
        emit_call(
            fb,
            append_bb,
            SsaTypeTable::VOID,
            self.py_decref,
            vec![py_s],
        );
        let arc_ok = emit_icmp(fb, append_bb, ICmpPred::Eq, arc, self.zero_i32);
        fb.terminate(
            append_bb,
            Term::CondBr {
                cond: arc_ok,
                then_bb: next_bb,
                else_bb: self.err_bb,
            },
        );
    }
}

pub(super) fn emit_c_abi_wrapper(
    name: &str,
    params: &[(String, ScalarTy)],
    ret: ScalarTy,
    impl_id: FuncId,
    span: SourceSpan,
) -> SsaFunction {
    let mut b = SsaModuleBuilder::new("", "");
    let p_refs: Vec<(&str, TypeId)> = params
        .iter()
        .map(|(n, t)| (n.as_str(), t.to_ssa()))
        .collect();
    let mut fb = b.begin_function(
        name,
        Linkage::External,
        CallingConv::C,
        p_refs,
        ret.to_ssa(),
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let err_slot = alloc_zero_err_slot(&mut fb, entry);
    let mut args = Vec::with_capacity(params.len() + 1);
    for i in 0..params.len() {
        args.push(fb.param_value(i));
    }
    args.push(err_slot);
    let r = emit_call(&mut fb, entry, ret.to_ssa(), impl_id, args);
    fb.terminate(
        entry,
        if ret == ScalarTy::Void {
            Term::Ret(None)
        } else {
            Term::Ret(Some(r))
        },
    );
    let mut f = finish_single_func(b, fb);
    f.span = Some(span);
    f
}

struct PyExtFns {
    arg_parse: FuncId,
    long_from: FuncId,
    float_from: FuncId,
    bool_from: FuncId,
    new_ref: FuncId,
    mod_create: FuncId,
}

fn declare_py_ext_fns(data: &mut SsaModuleData) -> PyExtFns {
    PyExtFns {
        arg_parse: declare_ext_fn(
            data,
            "PyArg_ParseTuple",
            &[SsaTypeTable::PTR, SsaTypeTable::PTR],
            SsaTypeTable::I32,
            true,
        ),
        long_from: declare_ext_fn(
            data,
            "PyLong_FromLongLong",
            &[SsaTypeTable::I64],
            SsaTypeTable::PTR,
            false,
        ),
        float_from: declare_ext_fn(
            data,
            "PyFloat_FromDouble",
            &[SsaTypeTable::F64],
            SsaTypeTable::PTR,
            false,
        ),
        bool_from: declare_ext_fn(
            data,
            "PyBool_FromLong",
            &[SsaTypeTable::I64],
            SsaTypeTable::PTR,
            false,
        ),
        new_ref: declare_ext_fn(
            data,
            "Py_NewRef",
            &[SsaTypeTable::PTR],
            SsaTypeTable::PTR,
            false,
        ),
        mod_create: declare_ext_fn(
            data,
            "PyModule_Create2",
            &[SsaTypeTable::PTR, SsaTypeTable::I32],
            SsaTypeTable::PTR,
            false,
        ),
    }
}

fn emit_py_exc_dispatch(
    fb: &mut FuncBuilder,
    data: &mut SsaModuleData,
    lowerer: &mut AotLowerer,
    raise_bb: BlockId,
    ecode: ValueId,
) {
    let exc_zdiv = lowerer.ensure_exc_global(data, "PyExc_ZeroDivisionError");
    let exc_val = lowerer.ensure_exc_global(data, "PyExc_ValueError");
    let exc_ovf = lowerer.ensure_exc_global(data, "PyExc_OverflowError");
    let msg_zdiv = lowerer.intern_cstr(data, "division or modulo by zero");
    let msg_val = lowerer.intern_cstr(data, "invalid argument value");
    let msg_ovf = lowerer.intern_cstr(data, "integer division or modulo overflow");
    let set_str = lowerer.ensure_py_err_set_string(data);

    let r_zdiv = fb.new_block("raise_zdiv");
    let r_val = fb.new_block("raise_val");
    let r_ovf = fb.new_block("raise_ovf");
    fb.terminate(
        raise_bb,
        Term::Switch {
            scrutinee: ecode,
            default_bb: r_val,
            cases: vec![(ERR_ZERO_DIV, r_zdiv), (ERR_OVERFLOW, r_ovf)],
        },
    );
    for (bb, exc_gid, msg_gid) in [
        (r_zdiv, exc_zdiv, msg_zdiv),
        (r_val, exc_val, msg_val),
        (r_ovf, exc_ovf, msg_ovf),
    ] {
        let exc_slot_addr = emit_global_addr(fb, bb, exc_gid);
        // CRITICAL: PyExc_* are `PyObject *` global variables; load the pointer value!
        let exc_ptr = emit_load(fb, bb, exc_slot_addr, SsaTypeTable::PTR, 8);
        let msg_ptr = emit_global_addr(fb, bb, msg_gid);
        emit_call(fb, bb, SsaTypeTable::VOID, set_str, vec![exc_ptr, msg_ptr]);
        let nul = fb.emit(bb, SsaTypeTable::PTR, Inst::ConstNull);
        fb.terminate(bb, Term::Ret(Some(nul)));
    }
}

fn emit_py_wrapper_fn(
    data: &mut SsaModuleData,
    lowerer: &mut AotLowerer,
    py: &PyExtFns,
    f: &FnDef<'_>,
) -> (GlobalId, FuncId) {
    let impl_id = lowerer.impl_ids[&f.name];
    let is_fall = lowerer.fallible.contains(&f.name);
    let fmt_str: String = f
        .params
        .iter()
        .map(|(_, t)| match t {
            ScalarTy::Int => 'L',
            ScalarTy::Float => 'd',
            ScalarTy::Bool => 'p',
            ScalarTy::Void => ' ',
        })
        .collect();
    let fmt_gid = lowerer.intern_cstr(data, &fmt_str);
    let name_gid = lowerer.intern_cstr(data, &f.name);

    let mut b = SsaModuleBuilder::new("", "");
    let mut fb = b.begin_function(
        format!("__utiny_pywrap_{}", f.name),
        Linkage::Internal,
        CallingConv::C,
        vec![("self", SsaTypeTable::PTR), ("args", SsaTypeTable::PTR)],
        SsaTypeTable::PTR,
        false,
    );
    let entry = fb.new_block("entry");
    let parsed_ok = fb.new_block("parsed_ok");
    let parse_fail = fb.new_block("parse_fail");
    fb.set_entry(entry);

    let mut slots = Vec::with_capacity(f.params.len());
    let mut parse_args = Vec::with_capacity(f.params.len() + 2);
    parse_args.push(fb.param_value(1));
    parse_args.push(emit_global_addr(&mut fb, entry, fmt_gid));
    for (_, pt) in &f.params {
        let (slot_ty, align) = match pt {
            ScalarTy::Int | ScalarTy::Void => (SsaTypeTable::I64, 8),
            ScalarTy::Float => (SsaTypeTable::F64, 8),
            ScalarTy::Bool => (SsaTypeTable::I32, 4),
        };
        let s = fb.alloca(entry, slot_ty, align);
        slots.push((s, *pt));
        parse_args.push(s);
    }
    let err_slot = is_fall.then(|| alloc_zero_err_slot(&mut fb, entry));

    let ok_rc = emit_call(&mut fb, entry, SsaTypeTable::I32, py.arg_parse, parse_args);
    let z0 = emit_const_int(&mut fb, entry, SsaTypeTable::I32, 0);
    let is_bad = emit_icmp(&mut fb, entry, ICmpPred::Eq, ok_rc, z0);
    fb.terminate(
        entry,
        Term::CondBr {
            cond: is_bad,
            then_bb: parse_fail,
            else_bb: parsed_ok,
        },
    );
    let nptr = fb.emit(parse_fail, SsaTypeTable::PTR, Inst::ConstNull);
    fb.terminate(parse_fail, Term::Ret(Some(nptr)));

    let mut call_args = Vec::with_capacity(slots.len() + 1);
    for (slot, pt) in slots {
        match pt {
            ScalarTy::Int => {
                call_args.push(emit_load(&mut fb, parsed_ok, slot, SsaTypeTable::I64, 8))
            }
            ScalarTy::Float => {
                call_args.push(emit_load(&mut fb, parsed_ok, slot, SsaTypeTable::F64, 8))
            }
            ScalarTy::Bool => {
                let b32 = emit_load(&mut fb, parsed_ok, slot, SsaTypeTable::I32, 4);
                let z32 = emit_const_int(&mut fb, parsed_ok, SsaTypeTable::I32, 0);
                call_args.push(emit_icmp(&mut fb, parsed_ok, ICmpPred::Ne, b32, z32));
            }
            ScalarTy::Void => {}
        }
    }
    if let Some(es) = err_slot {
        call_args.push(es);
    }
    let raw_ret = emit_call(&mut fb, parsed_ok, f.ret.to_ssa(), impl_id, call_args);
    let box_bb = if let Some(es) = err_slot {
        let ecode = emit_load(&mut fb, parsed_ok, es, SsaTypeTable::I32, 4);
        let z = emit_const_int(&mut fb, parsed_ok, SsaTypeTable::I32, 0);
        let has_err = emit_icmp(&mut fb, parsed_ok, ICmpPred::Ne, ecode, z);
        let raise_bb = fb.new_block("raise_py_exc");
        let ok_bb = fb.new_block("box_ret");
        fb.terminate(
            parsed_ok,
            Term::CondBr {
                cond: has_err,
                then_bb: raise_bb,
                else_bb: ok_bb,
            },
        );
        emit_py_exc_dispatch(&mut fb, data, lowerer, raise_bb, ecode);
        ok_bb
    } else {
        parsed_ok
    };

    let boxed = match f.ret {
        ScalarTy::Int => emit_call(
            &mut fb,
            box_bb,
            SsaTypeTable::PTR,
            py.long_from,
            vec![raw_ret],
        ),
        ScalarTy::Float => emit_call(
            &mut fb,
            box_bb,
            SsaTypeTable::PTR,
            py.float_from,
            vec![raw_ret],
        ),
        ScalarTy::Bool => {
            let z = fb.emit(
                box_bb,
                SsaTypeTable::I64,
                Inst::ZExt {
                    val: raw_ret,
                    to: SsaTypeTable::I64,
                },
            );
            emit_call(&mut fb, box_bb, SsaTypeTable::PTR, py.bool_from, vec![z])
        }
        ScalarTy::Void => {
            let none_gid = lowerer.ensure_none_struct(data);
            let np = emit_global_addr(&mut fb, box_bb, none_gid);
            emit_call(&mut fb, box_bb, SsaTypeTable::PTR, py.new_ref, vec![np])
        }
    };
    fb.terminate(box_bb, Term::Ret(Some(boxed)));
    let wrap_id = FuncId(data.functions.alloc(finish_single_func(b, fb)));
    (name_gid, wrap_id)
}

pub(super) fn emit_cpython_module_glue(
    data: &mut SsaModuleData,
    lowerer: &mut AotLowerer,
    mod_name: &str,
    fns: &[FnDef<'_>],
) {
    let py = declare_py_ext_fns(data);
    let mut method_entries: Vec<(GlobalId, FuncId)> = Vec::new();
    for f in fns {
        if !f.is_extern_stub {
            method_entries.push(emit_py_wrapper_fn(data, lowerer, &py, f));
        }
    }

    // Build exact LP64 CPython 3.12 structs:
    // PyObject (16B), PyModuleDef_Base (40B), PyMethodDef (32B), PyModuleDef (104B).
    let py_obj_ty = lowerer.ensure_py_obj_ty(data);
    let mod_base_ty = data.types.intern(SsaType::Struct {
        name: Some("PyModuleDef_Base".to_owned()),
        fields: vec![
            py_obj_ty,
            SsaTypeTable::PTR,
            SsaTypeTable::I64,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });
    let meth_def_ty = data.types.intern(SsaType::Struct {
        name: Some("PyMethodDef".to_owned()),
        fields: vec![
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::I32,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });
    let meth_arr_ty = data.types.intern(SsaType::Array {
        elem: meth_def_ty,
        len: (method_entries.len() + 1) as u64,
    });
    let mod_def_ty = data.types.intern(SsaType::Struct {
        name: Some("PyModuleDef".to_owned()),
        fields: vec![
            mod_base_ty,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::I64,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
            SsaTypeTable::PTR,
        ],
        packed: false,
    });

    let null_ptr = GlobalInit::Int {
        ty: SsaTypeTable::PTR,
        value: 0,
    };
    let mut meth_inits = Vec::with_capacity(method_entries.len() + 1);
    for (name_gid, wrap_id) in method_entries {
        meth_inits.push(GlobalInit::Aggregate(vec![
            GlobalInit::SymbolAddr(SymbolRef::Global(name_gid)),
            GlobalInit::SymbolAddr(SymbolRef::Func(wrap_id)),
            GlobalInit::Int {
                ty: SsaTypeTable::I32,
                value: METH_VARARGS,
            },
            null_ptr.clone(),
        ]));
    }
    meth_inits.push(GlobalInit::Aggregate(vec![
        null_ptr.clone(),
        null_ptr.clone(),
        GlobalInit::Int {
            ty: SsaTypeTable::I32,
            value: 0,
        },
        null_ptr.clone(),
    ]));
    let methods_gid = GlobalId(data.globals.alloc(GlobalData {
        name: format!("__utiny_pymethods_{mod_name}"),
        ty: meth_arr_ty,
        linkage: Linkage::Internal,
        is_const: true,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(meth_inits),
        span: None,
    }));

    let mod_name_gid = lowerer.intern_cstr(data, mod_name);
    let mod_def_gid = GlobalId(data.globals.alloc(GlobalData {
        name: format!("__utiny_pymod_{mod_name}"),
        ty: mod_def_ty,
        linkage: Linkage::Internal,
        // CPython mutates m_base when loading the extension module; MUST be writable `.data`.
        is_const: false,
        align: 8,
        section: None,
        init: GlobalInit::Aggregate(vec![
            GlobalInit::Aggregate(vec![
                GlobalInit::Aggregate(vec![
                    GlobalInit::Int {
                        ty: SsaTypeTable::I64,
                        value: 1,
                    },
                    null_ptr.clone(),
                ]),
                null_ptr.clone(),
                GlobalInit::Int {
                    ty: SsaTypeTable::I64,
                    value: 0,
                },
                null_ptr.clone(),
            ]),
            GlobalInit::SymbolAddr(SymbolRef::Global(mod_name_gid)),
            null_ptr.clone(),
            GlobalInit::Int {
                ty: SsaTypeTable::I64,
                value: (-1_i64) as u64 as u128,
            },
            GlobalInit::SymbolAddr(SymbolRef::Global(methods_gid)),
            null_ptr.clone(),
            null_ptr.clone(),
            null_ptr.clone(),
            null_ptr,
        ]),
        span: None,
    }));

    let mut b = SsaModuleBuilder::new("", "");
    let mut fb = b.begin_function(
        format!("PyInit_{mod_name}"),
        Linkage::External,
        CallingConv::C,
        Vec::new(),
        SsaTypeTable::PTR,
        false,
    );
    let entry = fb.new_block("entry");
    fb.set_entry(entry);
    let def_ptr = emit_global_addr(&mut fb, entry, mod_def_gid);
    let api_ver = emit_const_int(&mut fb, entry, SsaTypeTable::I32, PYTHON_API_VERSION);
    let m = emit_call(
        &mut fb,
        entry,
        SsaTypeTable::PTR,
        py.mod_create,
        vec![def_ptr, api_ver],
    );
    fb.terminate(entry, Term::Ret(Some(m)));
    data.functions.alloc(finish_single_func(b, fb));
}

pub(super) fn build_embedded_exe_module(
    module_id: &str,
    target_triple: &str,
    entry_path: &str,
    all_ws_py: &[(String, String)],
    bag: &mut DiagnosticBag,
) -> Option<SsaModule<Verified>> {
    let mut src_map = serde_json::Map::new();
    for (p, s) in all_ws_py {
        src_map.insert(normalize_slash(p), Value::String(s.clone()));
    }
    let json_text = serde_json::to_string(&Value::Object(src_map)).expect("serialize py sources");
    let py_json_lit = escape_py_ascii_str(&json_text);
    let py_entry_lit = escape_py_ascii_str(entry_path);

    let bootstrap = format!(
        r#"import importlib.abc, importlib.util, json, sys, types
_UTINY_SRCS = json.loads("{py_json_lit}")
_UTINY_ENTRY = "{py_entry_lit}"
_UTINY_PREFIX = _UTINY_ENTRY.rsplit("/", 1)[0] + "/" if "/" in _UTINY_ENTRY else ""

def _utiny_lookup(fullname):
    rel = fullname.replace(".", "/")
    cands = [
        (rel + "/__init__.py", True),
        (rel + ".py", False),
    ]
    if _UTINY_PREFIX:
        cands.extend([
            (_UTINY_PREFIX + rel + "/__init__.py", True),
            (_UTINY_PREFIX + rel + ".py", False),
        ])
    for path, is_pkg in cands:
        if path in _UTINY_SRCS:
            return path, is_pkg
    return None, False

class _UTinyLoader(importlib.abc.Loader):
    def __init__(self, path, is_pkg):
        self._path = path
        self._is_pkg = is_pkg
    def create_module(self, spec):
        return None
    def exec_module(self, module):
        module.__file__ = self._path
        if self._is_pkg:
            module.__path__ = [self._path.rsplit("/", 1)[0]]
        code = compile(_UTINY_SRCS[self._path], self._path, "exec")
        exec(code, module.__dict__)

class _UTinyFinder(importlib.abc.MetaPathFinder):
    def find_spec(self, fullname, path, target=None):
        found, is_pkg = _utiny_lookup(fullname)
        if found is None:
            return None
        spec = importlib.util.spec_from_loader(fullname, _UTinyLoader(found, is_pkg), is_package=is_pkg)
        spec.origin = found
        if is_pkg:
            spec.submodule_search_locations = [found.rsplit("/", 1)[0]]
        return spec

sys.meta_path.insert(0, _UTinyFinder())
_utiny_main = types.ModuleType("__main__")
_utiny_main.__file__ = _UTINY_ENTRY
_utiny_main.__package__ = ""
sys.modules["__main__"] = _utiny_main
exec(compile(_UTINY_SRCS[_UTINY_ENTRY], _UTINY_ENTRY, "exec"), _utiny_main.__dict__)
"#
    );

    let mut b = SsaModuleBuilder::new(module_id, target_triple);
    b.set_source_file(entry_path);
    let boot_gid = add_nul_cstr_global(&mut b, "__utiny_py_bootstrap", &bootstrap);
    let argv_key_gid = add_nul_cstr_global(&mut b, "__utiny_py_argv_key", "argv");
    let entry_gid = add_nul_cstr_global(&mut b, "__utiny_py_entry_path", entry_path);

    let py_init = b.declare_function(
        "Py_InitializeEx",
        CallingConv::C,
        vec![SsaTypeTable::I32],
        SsaTypeTable::VOID,
        false,
    );
    let py_list_new = b.declare_function(
        "PyList_New",
        CallingConv::C,
        vec![SsaTypeTable::I64],
        SsaTypeTable::PTR,
        false,
    );
    let py_decode_fs = b.declare_function(
        "PyUnicode_DecodeFSDefault",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::PTR,
        false,
    );
    let py_list_append = b.declare_function(
        "PyList_Append",
        CallingConv::C,
        vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_sys_set = b.declare_function(
        "PySys_SetObject",
        CallingConv::C,
        vec![SsaTypeTable::PTR, SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_decref = b.declare_function(
        "Py_DecRef",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::VOID,
        false,
    );
    let py_run = b.declare_function(
        "PyRun_SimpleString",
        CallingConv::C,
        vec![SsaTypeTable::PTR],
        SsaTypeTable::I32,
        false,
    );
    let py_fin = b.declare_function(
        "Py_FinalizeEx",
        CallingConv::C,
        Vec::new(),
        SsaTypeTable::I32,
        false,
    );

    let mut fb = b.begin_function(
        "main",
        Linkage::External,
        CallingConv::C,
        vec![("argc", SsaTypeTable::I32), ("argv", SsaTypeTable::PTR)],
        SsaTypeTable::I32,
        false,
    );
    let entry = fb.new_block("entry");
    let check_argc = fb.new_block("check_argc");
    let argv_fallback = fb.new_block("argv_fallback");
    let fallback_append = fb.new_block("fallback_append");
    let argv_cond = fb.new_block("argv_cond");
    let argv_body = fb.new_block("argv_body");
    let argv_append = fb.new_block("argv_append");
    let argv_next = fb.new_block("argv_next");
    let set_argv = fb.new_block("set_argv");
    let run_boot = fb.new_block("run_boot");
    let decref_list_err = fb.new_block("decref_list_err");
    let fin_err = fb.new_block("fin_err");
    fb.set_entry(entry);

    let argc = fb.param_value(0);
    let argv = fb.param_value(1);
    let i_slot = fb.alloca(entry, SsaTypeTable::I32, 4);
    let z = emit_const_int(&mut fb, entry, SsaTypeTable::I32, 0);
    let one = emit_const_int(&mut fb, entry, SsaTypeTable::I32, 1);
    let z64 = emit_const_int(&mut fb, entry, SsaTypeTable::I64, 0);
    let null_ptr = fb.emit(entry, SsaTypeTable::PTR, Inst::ConstNull);
    emit_store(&mut fb, entry, i_slot, z, 4);
    emit_call(&mut fb, entry, SsaTypeTable::VOID, py_init, vec![one]);
    let argv_list = emit_call(&mut fb, entry, SsaTypeTable::PTR, py_list_new, vec![z64]);
    let list_ok = emit_icmp(&mut fb, entry, ICmpPred::Ne, argv_list, null_ptr);
    fb.terminate(
        entry,
        Term::CondBr {
            cond: list_ok,
            then_bb: check_argc,
            else_bb: fin_err,
        },
    );

    let has_argc = emit_icmp(&mut fb, check_argc, ICmpPred::Sgt, argc, z);
    fb.terminate(
        check_argc,
        Term::CondBr {
            cond: has_argc,
            then_bb: argv_cond,
            else_bb: argv_fallback,
        },
    );

    let arg_ctx = EmbedArgCtx {
        argv_list,
        null_ptr,
        zero_i32: z,
        err_bb: decref_list_err,
        py_decode_fs,
        py_list_append,
        py_decref,
    };

    let ep = emit_global_addr(&mut fb, argv_fallback, entry_gid);
    arg_ctx.emit_decode_and_append(&mut fb, argv_fallback, fallback_append, set_argv, ep);

    let cur_i = emit_load(&mut fb, argv_cond, i_slot, SsaTypeTable::I32, 4);
    let more = emit_icmp(&mut fb, argv_cond, ICmpPred::Slt, cur_i, argc);
    fb.terminate(
        argv_cond,
        Term::CondBr {
            cond: more,
            then_bb: argv_body,
            else_bb: set_argv,
        },
    );

    let idx64 = fb.emit(
        argv_body,
        SsaTypeTable::I64,
        Inst::SExt {
            val: cur_i,
            to: SsaTypeTable::I64,
        },
    );
    let elem_ptr = fb.emit(
        argv_body,
        SsaTypeTable::PTR,
        Inst::Gep {
            base: argv,
            base_ty: SsaTypeTable::PTR,
            indices: vec![GepIndex::Elem(idx64)],
        },
    );
    let cstr = emit_load(&mut fb, argv_body, elem_ptr, SsaTypeTable::PTR, 8);
    arg_ctx.emit_decode_and_append(&mut fb, argv_body, argv_append, argv_next, cstr);

    let next_i = fb.emit(
        argv_next,
        SsaTypeTable::I32,
        Inst::BinOp {
            op: BinOp::Add,
            lhs: cur_i,
            rhs: one,
        },
    );
    emit_store(&mut fb, argv_next, i_slot, next_i, 4);
    fb.terminate(argv_next, Term::Br(argv_cond));

    let key_ptr = emit_global_addr(&mut fb, set_argv, argv_key_gid);
    let set_rc = emit_call(
        &mut fb,
        set_argv,
        SsaTypeTable::I32,
        py_sys_set,
        vec![key_ptr, argv_list],
    );
    emit_call(
        &mut fb,
        set_argv,
        SsaTypeTable::VOID,
        py_decref,
        vec![argv_list],
    );
    let set_ok = emit_icmp(&mut fb, set_argv, ICmpPred::Eq, set_rc, z);
    fb.terminate(
        set_argv,
        Term::CondBr {
            cond: set_ok,
            then_bb: run_boot,
            else_bb: fin_err,
        },
    );

    let bptr = emit_global_addr(&mut fb, run_boot, boot_gid);
    let rc = emit_call(&mut fb, run_boot, SsaTypeTable::I32, py_run, vec![bptr]);
    let frc = emit_call(&mut fb, run_boot, SsaTypeTable::I32, py_fin, Vec::new());
    let rc_bad = emit_icmp(&mut fb, run_boot, ICmpPred::Ne, rc, z);
    let frc_bad = emit_icmp(&mut fb, run_boot, ICmpPred::Ne, frc, z);
    let any_bad = fb.emit(
        run_boot,
        SsaTypeTable::I1,
        Inst::BinOp {
            op: BinOp::Or,
            lhs: rc_bad,
            rhs: frc_bad,
        },
    );
    let exit_code = fb.emit(
        run_boot,
        SsaTypeTable::I32,
        Inst::Select {
            cond: any_bad,
            then_val: one,
            else_val: z,
        },
    );
    fb.terminate(run_boot, Term::Ret(Some(exit_code)));

    emit_call(
        &mut fb,
        decref_list_err,
        SsaTypeTable::VOID,
        py_decref,
        vec![argv_list],
    );
    fb.terminate(decref_list_err, Term::Br(fin_err));

    emit_call(&mut fb, fin_err, SsaTypeTable::I32, py_fin, Vec::new());
    fb.terminate(fin_err, Term::Ret(Some(one)));
    b.finish_function(fb);

    match verify_ssa(b.finish()) {
        Ok(v) => Some(v),
        Err(eb) => {
            bag.merge(eb);
            None
        }
    }
}

fn escape_py_ascii_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii() && (c as u32) >= 0x20 && (c as u32) < 0x7f => out.push(c),
            c if (c as u32) <= 0xFFFF => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out
}
