//! What a manifest or a blob is named by: the SHA-256 of its bytes.

use crate::{Error, Result};
use sha2::{Digest as _, Sha256};
use std::{fmt, fmt::Write as _, io, str::FromStr};

/// The digest of some bytes: `sha256:` and their SHA-256 as 64 lower case
/// hexadecimal digits. There is no other kind.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest(String);

/// How a digest of SHA-256 begins.
const SHA256: &str = "sha256:";

impl Digest {
    /// # Errors
    ///
    /// [`Error::UnsupportedDigest`] for a digest of another algorithm, and
    /// [`Error::InvalidDigest`] for what is no digest: upper case digits, or
    /// more or fewer than 64 of them.
    pub fn new(text: &str) -> Result<Digest> {
        if let Some(hex) = text.strip_prefix(SHA256) {
            let lower = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
            return match hex.len() == 64 && hex.bytes().all(lower) {
                true => Ok(Digest(text.to_string())),
                false => Err(Error::InvalidDigest(text.to_string())),
            };
        }
        // what OCI has for a digest, of an algorithm that is not this one
        let written = text.split_once(':').is_some_and(|(algorithm, encoded)| {
            let word = |part: &str| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            };
            let symbol = |byte: u8| byte.is_ascii_alphanumeric() || b"=_-".contains(&byte);
            algorithm.split(['+', '.', '_', '-']).all(word)
                && !encoded.is_empty()
                && encoded.bytes().all(symbol)
        });
        match written {
            true => Err(Error::UnsupportedDigest(text.to_string())),
            false => Err(Error::InvalidDigest(text.to_string())),
        }
    }

    /// The digest of `bytes`.
    pub fn of(bytes: &[u8]) -> Digest {
        let mut hasher = Hasher::new();
        hasher.update(bytes);
        hasher.finish()
    }

    /// The whole of it: `sha256:` and the digits.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The 64 hexadecimal digits alone.
    pub fn hex(&self) -> &str {
        &self.0[SHA256.len()..]
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Digest {
    type Err = Error;

    fn from_str(text: &str) -> Result<Digest> {
        Digest::new(text)
    }
}

impl serde::Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Digest, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(from)?;
        Digest::new(&text).map_err(serde::de::Error::custom)
    }
}

/// Works out the digest of bytes as they pass: it is given them in pieces,
/// or written to, and then asked for the digest.
#[derive(Clone, Debug, Default)]
pub struct Hasher(Sha256);

impl Hasher {
    pub fn new() -> Hasher {
        Hasher::default()
    }

    /// Take `bytes` as what follows the bytes it has had.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The digest of the bytes it has had.
    pub fn finish(self) -> Digest {
        let mut text = String::with_capacity(SHA256.len() + 64);
        text.push_str(SHA256);
        for byte in self.0.finalize() {
            let _ = write!(text, "{byte:02x}");
        }
        Digest(text)
    }
}

impl io::Write for Hasher {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
