//! What an image is made of: descriptors, manifests and indexes.
//!
//! A manifest or an index is kept as the bytes it was read as, and is
//! written as those bytes and no others: its digest is theirs. What is
//! parsed out of it is for reading, and is never written back.

use crate::{Digest, Error, Result, error::too_large};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, str::FromStr};

/// The media types of manifests and indexes.
pub mod media_type {
    /// An OCI image manifest.
    pub const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
    /// An OCI image index.
    pub const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
    /// Docker's manifest, version 2 schema 2: read, and written only as it
    /// was.
    pub const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
    /// Docker's manifest list: read, and written only as it was.
    pub const DOCKER_MANIFEST_LIST: &str =
        "application/vnd.docker.distribution.manifest.list.v2+json";
}

/// The most bytes of a manifest or an index that are taken into memory:
/// 4 MiB. A larger one is [`Error::TooLarge`].
pub const MANIFEST_MAX: u64 = 4 * 1024 * 1024;

/// What is in JSON as a value or as `null`, with `null` taken as nothing.
fn or_default<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(from)?.unwrap_or_default())
}

/// What a machine must be to run an image.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Platform {
    /// The operating system, as Go names it: `linux`.
    pub os: String,
    /// The kind of processor, as Go names it: `amd64`, `arm64`.
    pub architecture: String,
    /// Which of the processor's kinds: `v8` of `arm64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The version of the operating system, where it matters.
    #[serde(
        default,
        rename = "os.version",
        skip_serializing_if = "Option::is_none"
    )]
    pub os_version: Option<String>,
}

impl Platform {
    /// The platform of the operating system `os` on the processor
    /// `architecture`: `Platform::new("linux", "arm64")`.
    pub fn new(os: impl Into<String>, architecture: impl Into<String>) -> Platform {
        Platform {
            os: os.into(),
            architecture: architecture.into(),
            variant: None,
            os_version: None,
        }
    }

    /// The same, of the variant `variant`.
    pub fn variant(mut self, variant: impl Into<String>) -> Platform {
        self.variant = Some(variant.into());
        self
    }

    /// The platform as it is written in its normal form, which is the one
    /// containerd has, so that two ways of writing one platform are one:
    ///
    /// - the operating system and the processor in lower case, and `macos`
    ///   as `darwin`;
    /// - `aarch64` as `arm64`, and `arm64` of the variant `v8` or `8` with
    ///   no variant;
    /// - `x86_64` and `x86-64` as `amd64`, and `amd64` of the variant `v1`
    ///   with no variant;
    /// - `i386` as `386`;
    /// - `armhf` as `arm` of the variant `v7`, `armel` as `arm` of `v6`,
    ///   and `arm` with no variant as `v7`; a variant of `arm` that is
    ///   written `5`, `6`, `7` or `8` as `v5`, `v6`, `v7` or `v8`.
    ///
    /// Anything else is as it was written. The version of the operating
    /// system is kept.
    pub fn normalized(&self) -> Platform {
        let os = match self.os.to_ascii_lowercase().as_str() {
            "macos" => "darwin".to_string(),
            other => other.to_string(),
        };
        let architecture = self.architecture.to_ascii_lowercase();
        let variant = self.variant.as_deref().map(str::to_ascii_lowercase);
        let variant = variant.as_deref();
        let (architecture, variant): (&str, Option<&str>) = match (architecture.as_str(), variant) {
            ("i386", variant) => ("386", variant),
            ("x86_64" | "x86-64" | "amd64", Some("v1")) => ("amd64", None),
            ("x86_64" | "x86-64" | "amd64", variant) => ("amd64", variant),
            ("aarch64" | "arm64", Some("v8" | "8")) => ("arm64", None),
            ("aarch64" | "arm64", variant) => ("arm64", variant),
            ("armhf", _) => ("arm", Some("v7")),
            ("armel", _) => ("arm", Some("v6")),
            ("arm", None | Some("7")) => ("arm", Some("v7")),
            ("arm", Some("5")) => ("arm", Some("v5")),
            ("arm", Some("6")) => ("arm", Some("v6")),
            ("arm", Some("8")) => ("arm", Some("v8")),
            (other, variant) => (other, variant),
        };
        Platform {
            os,
            architecture: architecture.to_string(),
            variant: variant.map(str::to_string),
            os_version: self.os_version.clone(),
        }
    }

    /// Whether `other` is this platform, each taken in its normal form: the
    /// same operating system and processor, and the same variant where this
    /// one has a variant. The version of the operating system is not looked
    /// at.
    pub fn matches(&self, other: &Platform) -> bool {
        let (wanted, has) = (self.normalized(), other.normalized());
        wanted.os == has.os
            && wanted.architecture == has.architecture
            && (wanted.variant.is_none() || wanted.variant == has.variant)
    }

    /// Whether `other` is the same platform as this, each taken in its
    /// normal form: the same operating system, processor and variant.
    pub fn same(&self, other: &Platform) -> bool {
        let (a, b) = (self.normalized(), other.normalized());
        a.os == b.os && a.architecture == b.architecture && a.variant == b.variant
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.os, self.architecture)?;
        match &self.variant {
            Some(variant) => write!(f, "/{variant}"),
            None => Ok(()),
        }
    }
}

impl FromStr for Platform {
    type Err = Error;

    /// `os/architecture` or `os/architecture/variant`, each part of letters,
    /// digits, `.`, `_` and `-`. What is read is given in its normal form,
    /// [`Platform::normalized`]: `linux/aarch64` is `linux/arm64`.
    fn from_str(text: &str) -> Result<Platform> {
        let part = |part: &&str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        };
        let parts: Vec<&str> = text.split('/').collect();
        match parts[..] {
            [os, architecture] if parts.iter().all(part) => {
                Ok(Platform::new(os, architecture).normalized())
            }
            [os, architecture, variant] if parts.iter().all(part) => {
                Ok(Platform::new(os, architecture)
                    .variant(variant)
                    .normalized())
            }
            _ => Err(Error::InvalidPlatform(text.to_string())),
        }
    }
}

/// Which platforms of an index are pulled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Platforms {
    /// Every manifest the index has.
    All,
    /// The manifests for these platforms, and no others.
    Only(Vec<Platform>),
}

impl Platforms {
    /// Whether what `descriptor` names is wanted.
    pub(crate) fn wants(&self, descriptor: &Descriptor) -> bool {
        match self {
            Platforms::All => true,
            Platforms::Only(wanted) => descriptor
                .platform
                .as_ref()
                .is_some_and(|has| wanted.iter().any(|want| want.matches(has))),
        }
    }
}

/// What names some bytes: their media type, their digest and their size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Descriptor {
    pub media_type: String,
    pub digest: Digest,
    pub size: u64,
    /// The platform of a manifest, as an index says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    #[serde(
        default,
        deserialize_with = "or_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub annotations: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_type: Option<String>,
}

impl Descriptor {
    /// What names the `size` bytes of the media type `media_type` whose
    /// digest is `digest`.
    pub fn new(media_type: impl Into<String>, digest: Digest, size: u64) -> Descriptor {
        Descriptor {
            media_type: media_type.into(),
            digest,
            size,
            platform: None,
            annotations: BTreeMap::new(),
            artifact_type: None,
        }
    }
}

/// An image for one platform: its configuration and its layers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    pub config: Descriptor,
    pub layers: Vec<Descriptor>,
    /// What this refers to, where it is not an image of its own.
    pub subject: Option<Descriptor>,
    pub annotations: BTreeMap<String, String>,
    pub artifact_type: Option<String>,
}

/// A list of manifests: the same image for each of several platforms.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Index {
    pub manifests: Vec<Descriptor>,
    pub subject: Option<Descriptor>,
    pub annotations: BTreeMap<String, String>,
    pub artifact_type: Option<String>,
}

/// What a document is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Manifest(Manifest),
    Index(Index),
}

/// Whether `document` and each thing it names are JSON objects. What reads
/// the fields of one by their names also takes an array of them in their
/// order, which nothing else that reads a manifest does: so an array is
/// refused, for a document to be to everybody what it is here.
fn objects(document: &Value) -> bool {
    let object = |value: &Value| value.is_null() || value.is_object();
    let named = |value: &Value| object(value) && object(&value["platform"]);
    let each = |value: &Value| match value {
        Value::Null => true,
        Value::Array(entries) => entries
            .iter()
            .all(|entry| entry.is_object() && named(entry)),
        _ => false,
    };
    document.is_object()
        && named(&document["config"])
        && named(&document["subject"])
        && each(&document["layers"])
        && each(&document["manifests"])
}

/// Everything a manifest or an index may have. A field that is not known
/// is passed over.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    schema_version: Option<u64>,
    media_type: Option<String>,
    config: Option<Descriptor>,
    layers: Option<Vec<Descriptor>>,
    manifests: Option<Vec<Descriptor>>,
    subject: Option<Descriptor>,
    #[serde(default, deserialize_with = "or_default")]
    annotations: BTreeMap<String, String>,
    artifact_type: Option<String>,
}

/// A manifest or an index, as the bytes it was read as, with what they say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    descriptor: Descriptor,
    bytes: Vec<u8>,
    body: Body,
}

impl Document {
    /// Read `bytes` as a manifest or an index. Which it is is said by its
    /// own `mediaType`, and by nothing else.
    ///
    /// # Errors
    ///
    /// - [`Error::TooLarge`] for more than [`MANIFEST_MAX`] bytes.
    /// - [`Error::InvalidManifest`] for what is not a JSON object, has a
    ///   field that is written twice, has no `schemaVersion` of 2 or no `mediaType`,
    ///   names something by what is not a SHA-256 digest or without its
    ///   size, or has what belongs to the other kind: an index with a
    ///   `config` or `layers`, or a manifest with `manifests`.
    /// - [`Error::UnsupportedMediaType`] for a `mediaType` that is not one
    ///   of the four in [`media_type`].
    pub fn parse(bytes: Vec<u8>) -> Result<Document> {
        let digest = Digest::of(&bytes);
        let what = || format!("the document {digest}");
        if bytes.len() as u64 > MANIFEST_MAX {
            return Err(too_large(what(), MANIFEST_MAX));
        }
        let bad = |why: &str| Error::InvalidManifest(what(), why.to_string());
        let raw: Raw = serde_json::from_slice(&bytes).map_err(|error| bad(&error.to_string()))?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|error| bad(&error.to_string()))?;
        if !objects(&value) {
            return Err(bad(
                "it, or something it names, is not written as a JSON object",
            ));
        }
        if raw.schema_version != Some(2) {
            return Err(bad("its schemaVersion is not 2"));
        }
        let Some(media_type) = raw.media_type else {
            return Err(bad("it does not say its mediaType"));
        };
        let body = match media_type.as_str() {
            media_type::OCI_MANIFEST | media_type::DOCKER_MANIFEST => {
                if raw.manifests.is_some() {
                    return Err(bad("it is a manifest, and has the manifests of an index"));
                }
                Body::Manifest(Manifest {
                    config: raw.config.ok_or_else(|| bad("it has no config"))?,
                    layers: raw.layers.ok_or_else(|| bad("it has no layers"))?,
                    subject: raw.subject,
                    annotations: raw.annotations,
                    artifact_type: raw.artifact_type,
                })
            }
            media_type::OCI_INDEX | media_type::DOCKER_MANIFEST_LIST => {
                if raw.config.is_some() || raw.layers.is_some() {
                    return Err(bad(
                        "it is an index, and has the config or layers of a manifest",
                    ));
                }
                Body::Index(Index {
                    manifests: raw.manifests.ok_or_else(|| bad("it has no manifests"))?,
                    subject: raw.subject,
                    annotations: raw.annotations,
                    artifact_type: raw.artifact_type,
                })
            }
            _ => return Err(Error::UnsupportedMediaType(what(), media_type)),
        };
        let descriptor = Descriptor::new(media_type, digest, bytes.len() as u64);
        Ok(Document {
            descriptor,
            bytes,
            body,
        })
    }

    /// What names the document: the media type it says it is, and the
    /// digest and the size of its bytes.
    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    pub fn digest(&self) -> &Digest {
        &self.descriptor.digest
    }

    pub fn media_type(&self) -> &str {
        &self.descriptor.media_type
    }

    /// The bytes it was read as.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn body(&self) -> &Body {
        &self.body
    }

    /// The manifest, if it is one.
    pub fn as_manifest(&self) -> Option<&Manifest> {
        match &self.body {
            Body::Manifest(manifest) => Some(manifest),
            Body::Index(_) => None,
        }
    }

    /// The index, if it is one.
    pub fn as_index(&self) -> Option<&Index> {
        match &self.body {
            Body::Manifest(_) => None,
            Body::Index(index) => Some(index),
        }
    }
}
