// Rust 模块：serde v1.0.219 的反序列化聚合（rustc 1.99.1，staticlib）。
//
// 同一批条目经 serde 的两个值反序列化器读入：
//   SeqDeserializer  把权重序列读成 Vec<u64>
//   MapDeserializer  把 (name, weight) 读成 BTreeMap<String, u64>
//
// serde 在这里做的是真实的 trait 派发：Visitor 逐个取数、错误类型为
// serde::de::value::Error。任何一步失败返回负数，C 侧的阶段码据此定位。

use serde::de::value::{Error as ValueError, MapDeserializer, SeqDeserializer,
                       StringDeserializer, U64Deserializer};
use serde::de::IntoDeserializer;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::CStr;
use std::os::raw::c_char;

/// 把以 '\n' 分隔、以 '\n' 结尾的名字串拆成向量。
fn split_packed(packed: &str) -> Vec<String> {
    let trimmed = packed.strip_suffix('\n').unwrap_or(packed);
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed.split('\n').map(|s| s.to_string()).collect()
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_serde_fold(
    packed: *const c_char,
    weights: *const i64,
    n: usize,
) -> i64 {
    if packed.is_null() || weights.is_null() || n == 0 {
        return -1;
    }

    let packed_str = match unsafe { CStr::from_ptr(packed) }.to_str() {
        Ok(s) => s,
        Err(_) => return -2,
    };
    let names = split_packed(packed_str);
    if names.len() != n {
        return -3;
    }

    // SAFETY: C 侧保证 weights 至少持有 n 个 i64，且调用期间不释放。
    let values: &[i64] = unsafe { core::slice::from_raw_parts(weights, n) };
    if values.iter().any(|v| *v < 0) {
        return -4;
    }

    // 序列：权重 -> Vec<u64>
    let seq: Vec<u64> = match Vec::<u64>::deserialize(SeqDeserializer::new(
        values.iter().map(|v| -> U64Deserializer<ValueError> {
            (*v as u64).into_deserializer()
        }),
    )) {
        Ok(v) => v,
        Err(_) => return -5,
    };
    if seq.len() != n {
        return -6;
    }

    // 映射：(name, weight) -> BTreeMap<String, u64>
    let pairs: Vec<(String, u64)> = names
        .iter()
        .zip(values.iter())
        .map(|(k, v)| (k.clone(), *v as u64))
        .collect();
    let map: BTreeMap<String, u64> = match BTreeMap::<String, u64>::deserialize(
        MapDeserializer::new(pairs.into_iter().map(|(k, v)| {
            let key: StringDeserializer<ValueError> = k.into_deserializer();
            let val: U64Deserializer<ValueError> = v.into_deserializer();
            (key, val)
        })),
    ) {
        Ok(m) => m,
        Err(_) => return -7,
    };
    if map.len() != n {
        return -8;
    }

    // 映射必须按键有序：BTreeMap 的遍历顺序即名字的字典序。
    let ordered: Vec<&String> = map.keys().collect();
    let mut expected = names.clone();
    expected.sort();
    if ordered.iter().zip(expected.iter()).any(|(a, b)| *a != b) {
        return -9;
    }

    let seq_sum: u64 = seq.iter().sum();
    let map_sum: u64 = map.values().sum();
    if seq_sum != map_sum {
        return -10;
    }

    (seq_sum + map_sum + seq.len() as u64) as i64
}
