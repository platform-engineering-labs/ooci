//! OCI images in object stores: build, publish, pull, sign and verify
//! without a registry server.
//!
//! The objects of a store are laid out as the paths of the OCI distribution
//! API, so that a store that is served over HTTPS is a registry any OCI
//! client pulls from, with nothing running.
//!
//! - A [`Name`] is what an image is called, `publisher/repo/image`, and a
//!   [`Reference`] is a name with a [`Tag`] or a [`Digest`].
//! - A [`Document`] is a manifest or an index, kept as the bytes it was
//!   read as. A [`Descriptor`] names some bytes by their media type, their
//!   digest and their size.
//! - A [`Layout`] is an OCI image layout in a directory: what an image is
//!   on a filesystem.
//! - A [`Registry`] is a store that holds images. It publishes one from a
//!   layout, and pulls one into a layout.
//! - An [`Entry`] is one thing in a layer, and [`Layout::add_layer`] makes a
//!   layer of entries, the same bytes for the same entries. An
//!   [`ImageBuilder`] makes an image of layers, and [`Layout::add_index`] an
//!   index of images for several platforms. [`Owners`] says which number a
//!   user of an image is. [`Layout::save`] writes a layout as a tar.
//! - A [`Signer`] signs an image that is in a registry, and a [`Trust`] is
//!   what a signature is verified against: who may sign an image is its
//!   publisher, the domain its name begins with, as [`opki`] has that
//!   domain. A signature is a Notary Project signature, in an [`Envelope`].
//!
//! Stores are read and written through [`ostore`], and each kind of store
//! is behind a feature of the same name as ostore's: `https`, `s3`, `gcs`
//! and `azure`. A directory and memory are always there. The feature `dns`
//! is for verifying against what a publisher has in DNS.
//!
//! The rules are in `Design.md`.
//!
//! ```
//! use ooci::{Layout, Local, Platforms, Reference, Registry};
//!
//! # fn main() -> ooci::Result<()> {
//! # let dir = tempfile::tempdir()?;
//! # let built = Layout::create(dir.path().join("built"))?;
//! # let config = br#"{"architecture":"arm64","os":"linux"}"#;
//! # let digest = ooci::Digest::of(config);
//! # built.add_blob(&digest, &mut &config[..])?;
//! # let manifest = format!(
//! #     r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"{digest}","size":{}}},"layers":[]}}"#,
//! #     config.len()
//! # );
//! # let added = built.add_manifest(manifest.as_bytes())?;
//! # built.set_ref("app", &added)?;
//! # let url = dir.path().join("store").display().to_string();
//! // `s3://bucket/path`, `gs://bucket/path`, `az://account/container/path`,
//! // `file:///srv/registry` or a path
//! let registry = Registry::open(&url)?;
//! let reference: Reference = "acme.com/tools/app:1.2.0".parse()?;
//!
//! // publish the image named `app` in a layout on disk
//! let published = registry.publish(&built, Local::Named("app"), &reference)?;
//!
//! // and pull it into another
//! let pulled = Layout::create(dir.path().join("pulled"))?;
//! let found = registry.pull(&reference, &Platforms::All, &pulled)?;
//! assert_eq!(found.digest, published.digest);
//! assert_eq!(registry.tags(reference.name())?[0].as_str(), "1.2.0");
//! # Ok(())
//! # }
//! ```

mod archive;
pub use archive::SaveOptions;
mod digest;
mod envelope;
mod error;
mod image;
mod layer;
mod layout;
mod model;
mod name;
mod owners;
mod paths;
mod registry;
mod sign;
mod tar;

pub use digest::{Digest, Hasher};
pub use envelope::{ENVELOPE_MAX, ENVELOPE_MEDIA_TYPE, Envelope, PAYLOAD_MEDIA_TYPE};
pub use error::{Error, Result};
pub use image::{CONFIG_MEDIA_TYPE, History, ImageBuilder, ImageConfig};
pub use layer::{
    Compression, Entry, LAYER_GZIP_MEDIA_TYPE, LAYER_MEDIA_TYPE, LAYER_READ_MAX,
    LAYER_ZSTD_MEDIA_TYPE, Layer, LayerOptions, write_layer,
};
pub use layout::{Layout, REF_NAME};
pub use model::{
    Body, Descriptor, Document, Index, MANIFEST_MAX, Manifest, Platform, Platforms, media_type,
};
pub use name::{Name, Pointer, Reference, Tag};
pub use opki;
pub use ostore;
pub use owners::{OWNERS_FILE_MAX, Owners};
pub use paths::{Paths, SYMLINK_MAX};
pub use registry::{
    BLOB_MEDIA_TYPE, CACHE_IMMUTABLE, CACHE_MUTABLE, DIGEST_METADATA, INDEX_DEPTH_MAX,
    JSON_MEDIA_TYPE, Limits, Local, PING_BODY, PING_KEY, PublishOptions, PullOptions, Registry,
    TAG_LIST_MAX, TAG_LIST_TRIES, blob_key, manifest_key, referrers_key, referrers_tag_key,
    tags_key,
};
pub use sign::{
    EMPTY_MEDIA_TYPE, Rejected, SIGNATURE_ARTIFACT_TYPE, SIGNATURES_MAX, SignOptions, Signature,
    Signed, Signer, THUMBPRINTS, Trust, Verified, certificates, snapshot, verify_envelope,
};

/// Sign what a descriptor names, and give the envelope of the signature,
/// with nothing asked of the signer: see [`Registry::sign`] for signing an
/// image.
pub use envelope::sign as sign_envelope;
