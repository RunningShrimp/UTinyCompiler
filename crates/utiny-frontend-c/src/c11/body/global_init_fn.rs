//! Synthetic module-level global initializer(s) (R2-01/R2-02 rework).
//!
//! Mutable file-scope globals must run their initializer EXACTLY ONCE at
//! program start. Per-function prologue replay would reset mutations made by
//! earlier calls, and the entry function only sees its own TU's globals
//! (single-TU view), so cross-TU initializers never ran (found via the
//! DaveGamble/cJSON acceptance case: `static internal_hooks global_hooks` in
//! cJSON.c stayed zero-filled and the first indirect call crashed with
//! E-VM-NULL-CALL). Instead the module emits one synthetic
//! `__utiny_globals_init` function; the linker collects `module.init_functions`,
//! remaps the indices, and prepends a `CallDirect` to each before the linked
//! entry function's first instruction. The linked program does not retain the
//! init list, so runtimes execute it exactly once and the dormant VM
//! `__utiny_globals_init` hook never fires in addition.
//!
//! r18-c50: one function has a hard 1024-local-slot budget
//! (`MAX_LOCAL_SLOTS`). A TU with many globals, or with enough cumulative
//! initialization temporaries, cannot fit into one function. Build one
//! function first (the common case, identical to the original shape); on
//! E-LOCAL-SLOT-LIMIT discard the attempt and split the dependency-ordered
//! globals into contiguous `__utiny_globals_init*` functions. Each function
//! has its own slot budget; concatenating the chunks preserves the exact
//! single-function initialization order.
//!
//! Const globals also replay their initializer here (their per-function
//! prologue replay stays: constant expressions are idempotent and
//! `mem.mark_readonly` is idempotent), so cross-TU const cells are
//! non-zero even for functions of the entry TU that never reference them.

use super::*;

pub(in crate::c11) const GLOBALS_INIT_FN_NAME: &str = "__utiny_globals_init";
const GLOBALS_INIT_CHUNK_SIZE: usize = 64;

fn globals_init_fn_name(index: usize) -> String {
    if index == 0 {
        GLOBALS_INIT_FN_NAME.to_owned()
    } else {
        format!("{GLOBALS_INIT_FN_NAME}_{index}")
    }
}

pub(in crate::c11) fn build_global_init_function(
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    file: &str,
    mut bag: Option<&mut DiagnosticBag>,
    recovery_steps: usize,
) -> C11Result<(Vec<FunctionIrV2>, usize)> {
    // N-01d (2026-12-18): extern-only interface declarations own no storage
    // in this TU — binding them here would put their GlobalCell into the
    // init-segment run and make the emitters treat a cell the next TU owns
    // as TU-defined. Keep them out (order_all_globals dedups by name
    // last-wins, so this preserves the pre-existing tentative-decl order).
    // W9M-3: an initializer may still reference such an object
    // (`global_init_refs_fn`); the reference never makes it TU-defined.
    let ordered = super::order_globals_fn::order_all_globals(symbols.globals)
        .into_iter()
        .filter(|gv| !gv.is_extern_interface)
        .collect::<Vec<_>>();
    if ordered.is_empty() {
        return Ok((Vec::new(), recovery_steps));
    }
    let bag_len = bag.as_ref().map_or(0, |b| b.len());
    let env_before = env.clone();
    let single = super::global_init_chunk_fn::build_global_init_chunk(
        GLOBALS_INIT_FN_NAME,
        &ordered,
        symbols,
        env,
        file,
        bag.as_deref_mut(),
        recovery_steps,
    );
    match single {
        Ok((func, rem)) => Ok((vec![func], rem)),
        Err(err) if err.code == "E-LOCAL-SLOT-LIMIT" => {
            *env = env_before;
            if let Some(scratch) = bag.as_deref_mut() {
                scratch.truncate(bag_len);
            }
            let mut functions = Vec::new();
            let mut rem = recovery_steps;
            for part in ordered.chunks(GLOBALS_INIT_CHUNK_SIZE) {
                let name = globals_init_fn_name(functions.len());
                let (func, next) = super::global_init_chunk_fn::build_global_init_chunk(
                    &name,
                    part,
                    symbols,
                    env,
                    file,
                    bag.as_deref_mut(),
                    rem,
                )?;
                rem = next;
                functions.push(func);
            }
            Ok((functions, rem))
        }
        Err(err) => Err(err),
    }
}
