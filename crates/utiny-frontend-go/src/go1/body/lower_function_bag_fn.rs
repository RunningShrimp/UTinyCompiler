use super::*;

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn lower_function_bag<'a>(
    decl: &FunctionDecl<'a>,
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Option<FunctionIrV2> {
    let steps_in = *recovery_steps;
    match lower_function_impl(
        decl,
        definitions,
        indices,
        pkg_consts,
        templates,
        env,
        emit_ir,
        facts,
        Some(bag),
        steps_in,
    ) {
        Ok((ir, rem)) => {
            *recovery_steps = rem;
            ir
        }
        Err(err) => {
            bag.push_boxed(err);
            *recovery_steps = recovery_steps.saturating_sub(1);
            None
        }
    }
}
