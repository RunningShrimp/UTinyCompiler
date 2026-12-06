use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub fn serialize<S: Serializer>(
    variants: &[(String, i128)],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let encoded: Vec<(&str, String)> = variants
        .iter()
        .map(|(k, v)| (k.as_str(), v.to_string()))
        .collect();
    encoded.serialize(serializer)
}

pub fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, i128)>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Val {
        Str(String),
        Int(i64),
    }
    let raw: Vec<(String, Val)> = Vec::deserialize(deserializer)?;
    raw.into_iter()
        .map(|(k, v)| match v {
            Val::Str(s) => s
                .parse::<i128>()
                .map(|n| (k, n))
                .map_err(serde::de::Error::custom),
            Val::Int(n) => Ok((k, i128::from(n))),
        })
        .collect()
}
