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
    ///
    /// The same is given of the list of what refers to an image, where a
    /// signature is written: the signature is in the store, and is not
    /// listed.
    #[error(
        "{0} was changed by another writer {1} times in a row, and does not list what was written yet"
    )]
    Conflict(String, u32),
    /// The store does not say which version of an object it has, so the list
    /// of tags cannot be changed without losing what another may have
    /// written. Holds the key of the list.
    #[error("the store says no version of {0}, so it cannot be changed safely")]
    Unversioned(String),
    /// A registry that was opened to be read was asked to publish.
    #[error("the registry was opened to be read, and is not written")]
    ReadOnly,
    /// Bytes are not the envelope of a Notary Project signature, as its JWS
    /// envelope is written. Holds why.
    #[error("the envelope of the signature is not one: {0}")]
    InvalidEnvelope(String),
    /// A signature is of a kind that is not verified here: another
    /// algorithm than ES256, a COSE envelope, the signing scheme of a
    /// signing authority, a timestamp of a timestamping authority, or a
    /// critical header that is not known. Nothing says it is not a good
    /// signature. Holds which it was.
    #[error("the signature is of a kind that is not verified here: {0}")]
    UnsupportedSignature(String),
    /// A signature is of something else than the image: what its payload
    /// names, or the subject of its manifest, is another. Holds the digest
    /// that was wanted, and the one that was found.
    #[error("the signature is of {found}, and not of {wanted}")]
    WrongTarget { wanted: String, found: String },
    /// A signer is certified for another domain than the publisher of the
    /// image, which is the first part of its name. Holds the publisher, and
    /// the domain of the signer.
    #[error("the signer is certified for {found}, and the image is published by {wanted}")]
    WrongPublisher { wanted: String, found: String },
    /// The signer said that what it signed is not to be used from a time
    /// on, and that time has come. Holds the time.
    #[error("what was signed is not to be used since {0}")]
    SignatureExpired(String),
    /// A certificate of a signer's chain is no longer valid, where the
    /// chain is the one the signature carries and only the roots are
    /// trusted. Holds the name of the certificate.
    #[error("the certificate {0:?} is no longer valid")]
    CertificateExpired(String),
    /// Nothing that refers to an image is a signature. Holds the image.
    #[error("{0} is not signed")]
    NotSigned(String),
    /// An image has signatures, and none of them holds. Holds the image,
    /// and each signature with why it does not. The code is the code of
    /// that reason where every signature has the same one, and
    /// `no-valid-signature` where they differ.
    #[error("none of the signatures of {0} holds{why}", why = reasons(.1))]
    NoValidSignature(String, Vec<crate::Rejected>),
    /// A key cannot make a signature of an image: only ECDSA P-256 can.
    /// Holds the key's algorithm.
    #[error("a key of {0} does not sign an image: only one of ECDSA P-256 does")]
    UnsupportedKey(String),
    /// A signer's key and its chain do not go together, or the chain is not
    /// valid at the time of signing. Holds why.
    #[error("the signer cannot sign: {0}")]
    InvalidSigner(String),
    /// What opki says of a publisher's trust, of a certificate or of a
    /// signature. The code is opki's own, as `certificate-not-found`,
    /// `not-valid-at-signing` and `bad-signature` are.
    #[error(transparent)]
    Trust(#[from] opki::Error),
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
            Error::InvalidEnvelope(_) => "invalid-envelope",
            Error::UnsupportedSignature(_) => "unsupported-signature",
            Error::WrongTarget { .. } => "wrong-target",
            Error::WrongPublisher { .. } => "wrong-publisher",
            Error::SignatureExpired(_) => "signature-expired",
            Error::CertificateExpired(_) => "certificate-expired",
            Error::NotSigned(_) => "not-signed",
            Error::NoValidSignature(_, rejected) => {
                let mut codes = rejected.iter().map(|one| one.error.code());
                match codes.next() {
                    Some(first) if codes.all(|code| code == first) => first,
                    _ => "no-valid-signature",
                }
            }
            Error::UnsupportedKey(_) => "unsupported-key",
            Error::InvalidSigner(_) => "invalid-signer",
            Error::Trust(error) => error.code(),
            Error::Store(error) => error.code(),
            Error::Io(_) => "io",
        }
    }
}

/// Why each signature was refused, as what follows the first line of an
/// error.
fn reasons(rejected: &[crate::Rejected]) -> String {
    let mut text = String::new();
    for one in rejected {
        text.push_str(&format!("\n  {}: {}", one.digest, one.error));
    }
    text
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
