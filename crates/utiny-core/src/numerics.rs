use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

mod big_int;
mod big_int_2;
mod data_model_version;
mod eval_float_to_int_c11_fn;
mod eval_int_op_fn;
mod mul;

pub use big_int_2::ExactFloat;
use big_int_2::{add_magnitudes, cmp_magnitude, shift_in_one, sub_magnitude, trim_limbs};
pub use data_model_version::{
    CANONICAL_F32_QNAN, CANONICAL_F64_QNAN, DATA_MODEL_VERSION, FloatClass, FloatToIntFault,
    IntFault, IntOverflowPolicy, NUMERIC_SEMANTICS_VERSION, NumericCmp, NumericComplexOp,
    NumericFloatOp, NumericIntOp, ScalarFloatError, TYPE_RULES_VERSION, canonicalize_f32,
    canonicalize_f64, classify_f32, classify_f64, eval_int_cast, eval_int_cmp, mask_for_bits,
    sign_extend, truncate_bits,
};
pub use eval_float_to_int_c11_fn::{
    BigInt, eval_f32_to_f64, eval_f64_to_f32, eval_float_to_int_c11, eval_float_to_int_go,
    eval_int_to_f32, eval_int_to_f64,
};
pub use eval_int_op_fn::{
    eval_complex64_eq, eval_complex64_op, eval_complex128_eq, eval_complex128_op, eval_f32_cmp,
    eval_f32_op, eval_f64_cmp, eval_f64_op, eval_int_op,
};
use mul::signed_from_parts;
