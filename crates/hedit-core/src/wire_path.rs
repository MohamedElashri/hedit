//! Lossless Unix path bytes, including when a Windows client displays them.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WirePath(#[serde(with = "crate::wire_path")] pub PathBuf);

#[cfg(not(unix))]
const BYTE_PREFIX: &str = "hedit-bytes:";

pub fn bytes(path: &std::path::Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        let text = path.to_string_lossy();
        if let Some(hex) = text.strip_prefix(BYTE_PREFIX) {
            if hex.len() % 2 == 0 {
                if let Some(bytes) = hex
                    .as_bytes()
                    .chunks(2)
                    .map(|p| {
                        std::str::from_utf8(p)
                            .ok()
                            .and_then(|s| u8::from_str_radix(s, 16).ok())
                    })
                    .collect::<Option<Vec<_>>>()
                {
                    return bytes;
                }
            }
        }
        text.as_bytes().to_vec()
    }
}
pub fn from_bytes(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        if let Some(text) = std::str::from_utf8(&bytes)
            .ok()
            .filter(|text| !text.starts_with(BYTE_PREFIX))
        {
            return PathBuf::from(text);
        }
        PathBuf::from(format!(
            "{BYTE_PREFIX}{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ))
    }
}
pub fn serialize<S: Serializer>(p: &std::path::Path, s: S) -> Result<S::Ok, S::Error> {
    bytes(p).serialize(s)
}
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    Vec::<u8>::deserialize(d).map(from_bytes)
}
pub mod option {
    use super::*;
    pub fn serialize<S: Serializer>(p: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        p.as_ref().map(|p| bytes(p)).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        Option::<Vec<u8>>::deserialize(d).map(|p| p.map(from_bytes))
    }
}
pub mod vec {
    use super::*;
    pub fn serialize<S: Serializer>(p: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        p.iter().map(|p| bytes(p)).collect::<Vec<_>>().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        Vec::<Vec<u8>>::deserialize(d).map(|p| p.into_iter().map(from_bytes).collect())
    }
}

/// JSON object keys cannot carry byte paths. Use a sequence of typed pairs.
pub mod map {
    use super::*;
    use std::collections::HashMap;

    pub fn serialize<S: Serializer>(
        paths: &HashMap<PathBuf, String>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(paths.iter().map(|(path, text)| (bytes(path), text)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<HashMap<PathBuf, String>, D::Error> {
        let pairs = Vec::<(WirePath, String)>::deserialize(d)?;
        let mut paths = HashMap::with_capacity(pairs.len());
        for (WirePath(path), text) in pairs {
            if paths.insert(path, text).is_some() {
                return Err(serde::de::Error::custom("Duplicate workspace path."));
            }
        }
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_paths_and_the_literal_byte_prefix_keep_distinct_identities() {
        let literal = b"hedit-bytes:ff";
        let raw = b"\xff";
        let literal_path = from_bytes(literal.to_vec());
        let raw_path = from_bytes(raw.to_vec());
        assert_ne!(literal_path, raw_path);
        assert_eq!(bytes(&literal_path), literal);
        assert_eq!(bytes(&raw_path), raw);
    }
}
