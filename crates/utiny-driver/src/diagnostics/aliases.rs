use super::*;

// 13. Legacy and internal constraint aliases
pub(super) fn add_legacy_aliases(reg: &mut ExplainRegistry) {
    for &(alias, target) in &[
        ("type.assign.exact", "E-TYPE-ASSIGN"),
        ("type.argument.exact", "E-TYPE-ARGUMENT"),
        ("target.local_slots", "E-LOCAL-SLOT-LIMIT"),
        ("go1/0.2.assign.exact-type", "E-TYPE-ASSIGN"),
        ("go1/0.2.return.exact-type", "E-TYPE-RETURN"),
        ("go1/0.2.operator.bool", "E-TYPE-OPERATOR"),
        ("go1/0.2.operator.exact-type", "E-TYPE-OPERATOR"),
        ("go1/0.2.conversion.explicit", "type.conversion.go_explicit"),
        ("go1/0.2.const.representable", "E-TYPE-CONST-OVERFLOW"),
        ("stmt.loop_control", "E-GO0-LOOP-CONTROL"),
        ("arith.divide", "E-GO0-DIV-ZERO"),
        ("type.materialize", "E-GO0-CONST-RANGE"),
        ("type.pointer", "E-UNSUPPORTED-FEATURE"),
        ("stmt.range", "E-UNSUPPORTED-FEATURE"),
    ] {
        reg.register_alias(alias, target);
    }
}
