use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::invalid::Invalid;

/// A SHA-256 hash as 64 lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Sha256Hex(String);

impl Sha256Hex {
    /// The hash of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(
            Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }
}

impl TryFrom<String> for Sha256Hex {
    type Error = Invalid;

    fn try_from(text: String) -> Result<Self, Invalid> {
        let valid =
            text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));

        valid.then_some(Self(text)).ok_or(Invalid::Hash)
    }
}

impl fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_is_lowercase_hex() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

        assert_eq!(Sha256Hex::of(b"").to_string(), empty);
        assert_eq!(
            Sha256Hex::try_from(empty.to_owned()),
            Ok(Sha256Hex::of(b""))
        );

        for bad in [&empty[1..], &empty.to_uppercase(), &format!("{empty}0"), ""] {
            assert_eq!(Sha256Hex::try_from(bad.to_owned()), Err(Invalid::Hash));
        }
    }
}
