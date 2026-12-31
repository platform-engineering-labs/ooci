use std::path::Path;

/// Everything this crate reports.
///
/// Each error has a code, [`Error::code`], which does not change. What is
/// written of an error is for a person, and may.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Text is not the name of an image. Holds the text, and why.
    #[error("{0:?} is not the name of an image: {1}")]
    InvalidName(String, &'static str),
    /// Text is not a tag. Holds the text.
    #[error("{0:?} is not a tag")]
    InvalidTag(String),
    /// A tag of the form `sha256-<hex>` is kept for what refers to an image,
    /// and is not a tag an image is published under. Holds the tag.
    #[error("the tag {0:?} is reserved for what refers to an image")]
    ReservedTag(String),
    /// Text is not a digest. Holds the text.
    #[error("{0:?} is not a digest")]
    InvalidDigest(String),
    /// Text is a digest, of an algorithm other than SHA-256. Holds the text.
    #[error("{0:?} is not a SHA-256 digest, which is the only kind there is here")]
    UnsupportedDigest(String),
    /// Text does not name a platform. Holds the text.
    #[error("{0:?} is not a platform: one is written os/architecture or os/architecture/variant")]
    InvalidPlatform(String),
    /// Text is not a name an image is given in a layout. Holds the text.
    #[error("{0:?} is not a ref name of an image layout")]
    InvalidRefName(String),
    /// Bytes are not a manifest or an index. Holds what they were to be, and
    /// why they are not.
    #[error("{0} is not a manifest or an index: {1}")]
    InvalidManifest(String, String),
    /// A manifest or an index says it is of a media type that is not one of
    /// the four there are. Holds what it was, and the media type.
    #[error("{0} is of the media type {1:?}, which is not that of a manifest or an index")]
    UnsupportedMediaType(String, String),
    /// Something is more than is taken: a manifest, an index or a list of
    /// tags that is larger than what is read into memory, or a pull that
    /// is of more bytes or more objects than its limits allow. Holds what it
    /// was, the limit, and what the limit counts: `bytes` or `objects`.
    #[error("{what} is more than {limit} {of}")]
    TooLarge {
        what: String,
        limit: u64,
        of: &'static str,
    },
    /// The bytes that were found are not the ones the digest names. Holds
    /// what was read, the digest that was wanted, and the one that was found.
    #[error("{what} is not what its digest says: wanted {wanted}, found {found}")]
    DigestMismatch {
        what: String,
        wanted: String,
        found: String,
    },
    /// What was found is not the size that was said of it. Holds what was
    /// read, the size that was wanted, and the size that was found: where
    /// more was found than was wanted, reading stopped there.
    #[error("{what} is not the size that is said of it: wanted {wanted} bytes, found {found}")]
    SizeMismatch {
        what: String,
        wanted: u64,
        found: u64,
    },
    /// What was asked for is not there: a tag or a digest in a store, or a
    /// name or a digest in a layout.
    #[error("{0} is not there")]
    NotFound(String),
    /// A part of an image is not there: a blob or a manifest that a manifest
    /// or an index names. Holds the part, and where it was looked for.
    #[error("{0} is not in {1}")]
    MissingContent(String, String),
    /// An index has no manifest for any platform that was asked for. Holds
    /// the index.
    #[error("{0} has no manifest for a platform that was asked for")]
    NoMatchingPlatform(String),
    /// A directory is not an OCI image layout, or cannot be made one. Holds
    /// the directory, and why.
    #[error("{0} is not an OCI image layout: {1}")]
    InvalidLayout(String, String),
    /// The list of an image's tags in a store is not one. Holds its key, and
    /// why.
    #[error("{0} is not a list of tags: {1}")]
    InvalidTagList(String, String),
    /// The list of an image's tags was written by another each time it was
    /// about to be written. The image and its tag are published: the list
    /// does not have the tag yet. Holds the key of the list, and how many
    /// times it was tried.
    #[error("{0} was changed by another writer {1} times in a row, and does not list the tag yet")]
    Conflict(String, u32),
    /// The store does not say which version of an object it has, so the list
    /// of tags cannot be changed without losing what another may have
    /// written. Holds the key of the list.
    #[error("the store says no version of {0}, so it cannot be changed safely")]
    Unversioned(String),
    /// A registry that was opened to be read was asked to publish.
    #[error("the registry was opened to be read, and is not written")]
    ReadOnly,
    /// The store failed. The code is the store's own: `invalid-store`,
    /// `invalid-key`, `access-denied`, `no-credentials`, `unsupported` or
    /// `io`.
    #[error(transparent)]
    Store(#[from] ostore::Error),
    /// Reading or writing a file failed. The message names the file or the
    /// directory.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// The error's code: lowercase words joined by hyphens. It is the same
    /// in every implementation, and does not change. An error of the store's
    /// has the code the store gave it.
    pub fn code(&self) -> &'static str {
        match self {
            Error::InvalidName(..) => "invalid-name",
            Error::InvalidTag(_) => "invalid-tag",
            Error::ReservedTag(_) => "reserved-tag",
            Error::InvalidDigest(_) => "invalid-digest",
            Error::UnsupportedDigest(_) => "unsupported-digest",
            Error::InvalidPlatform(_) => "invalid-platform",
            Error::InvalidRefName(_) => "invalid-ref-name",
            Error::InvalidManifest(..) => "invalid-manifest",
            Error::UnsupportedMediaType(..) => "unsupported-media-type",
            Error::TooLarge { .. } => "too-large",
            Error::DigestMismatch { .. } => "digest-mismatch",
            Error::SizeMismatch { .. } => "size-mismatch",
            Error::NotFound(_) => "not-found",
            Error::MissingContent(..) => "missing-content",
            Error::NoMatchingPlatform(_) => "no-matching-platform",
            Error::InvalidLayout(..) => "invalid-layout",
            Error::InvalidTagList(..) => "invalid-tag-list",
            Error::Conflict(..) => "conflict",
            Error::Unversioned(_) => "unversioned",
            Error::ReadOnly => "read-only",
            Error::Store(error) => error.code(),
            Error::Io(_) => "io",
        }
    }
}

/// Something that is more bytes than `limit`.
pub(crate) fn too_large(what: impl Into<String>, limit: u64) -> Error {
    Error::TooLarge {
        what: what.into(),
        limit,
        of: "bytes",
    }
}

/// The error of a read or a write of `path` that failed: `error`, saying
/// which path it was.
pub(crate) fn io_at(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |error| {
        Error::Io(std::io::Error::new(
            error.kind(),
            format!("{}: {error}", path.display()),
        ))
    }
}
