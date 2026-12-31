//! Images in an object store that is laid out as a registry.
//!
//! The objects are under the paths of the OCI distribution API, so that a
//! store that is served over HTTPS is a registry any OCI client pulls from,
//! with nothing running.

use crate::{
    Body, Descriptor, Digest, Document, Error, Layout, Name, Platform, Platforms, Pointer,
    Reference, Result, Tag, error::io_at, error::too_large, media_type, model::MANIFEST_MAX,
};
use ostore::{Got, Meta, ObjectKey, Size, Source, Store, When, Wrote};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::BTreeSet,
    io::{self, Write},
};

/// The key of the object that answers `/v2/`, which a client asks for before
/// anything else.
pub const PING_KEY: &str = "v2/";
/// What the object that answers `/v2/` holds.
pub const PING_BODY: &str = "{}";
/// The media type of a blob in a store.
pub const BLOB_MEDIA_TYPE: &str = "application/octet-stream";
/// The media type of a list of tags, and of the object that answers `/v2/`.
pub const JSON_MEDIA_TYPE: &str = "application/json";
/// The `Cache-Control` of an object that is named by its digest, and so
/// never changes.
pub const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// The `Cache-Control` of an object that changes: a tag, a list of tags, and
/// the object that answers `/v2/`.
pub const CACHE_MUTABLE: &str = "no-cache";
/// The name of the metadata that every manifest and index is written with,
/// and every list of what refers to an image: the digest of the object's
/// bytes, as `sha256:<hex>`.
pub const DIGEST_METADATA: &str = "docker-content-digest";
/// The most bytes of a list of tags that are taken into memory: 4 MiB.
pub const TAG_LIST_MAX: u64 = 4 * 1024 * 1024;
/// How many times a list of tags is read and written again where another
/// writer changed it in between, before publishing gives up on it.
pub const TAG_LIST_TRIES: u32 = 10;
/// How deep indexes may be inside indexes.
pub const INDEX_DEPTH_MAX: usize = 4;
/// How many times the reading of one blob is taken up again from where it
/// stopped.
const RESUMES: u32 = 3;

/// The key of a manifest or an index of the image `name`, by its tag or by
/// its digest: `v2/<name>/manifests/<tag>` or
/// `v2/<name>/manifests/sha256:<hex>`.
pub fn manifest_key(name: &Name, pointer: &Pointer) -> String {
    match pointer {
        Pointer::Tag(tag) => format!("v2/{name}/manifests/{tag}"),
        Pointer::Digest(digest) => format!("v2/{name}/manifests/{digest}"),
    }
}

/// The key of a blob of the image `name`: `v2/<name>/blobs/sha256:<hex>`.
pub fn blob_key(name: &Name, digest: &Digest) -> String {
    format!("v2/{name}/blobs/{digest}")
}

/// The key of the list of the tags of the image `name`:
/// `v2/<name>/tags/list`.
pub fn tags_key(name: &Name) -> String {
    format!("v2/{name}/tags/list")
}

/// The key of the list of what refers to the manifest or the index `digest`
/// of the image `name`: `v2/<name>/referrers/sha256:<hex>`.
pub fn referrers_key(name: &Name, digest: &Digest) -> String {
    format!("v2/{name}/referrers/{digest}")
}

/// The key of the same list under the tag that clients fall back to where
/// the other is not there: `v2/<name>/manifests/sha256-<hex>`.
pub fn referrers_tag_key(name: &Name, digest: &Digest) -> String {
    format!("v2/{name}/manifests/sha256-{}", digest.hex())
}

/// Which image of a layout is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local<'a> {
    /// The one that has this name in the layout's `index.json`.
    Named(&'a str),
    /// The one whose manifest or index has this digest.
    Digest(&'a Digest),
}

/// The list of an image's tags, as the registry API gives it.
#[derive(Serialize, Deserialize)]
struct TagList {
    #[serde(default)]
    name: String,
    #[serde(default, deserialize_with = "nothing_as_none")]
    tags: Vec<String>,
}

fn nothing_as_none<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(from)?.unwrap_or_default())
}

/// What a store is held as: to read and write, or to read.
enum Held {
    Store(Box<dyn Store>),
    Source(Box<dyn Source>),
}

/// A registry in an object store.
pub struct Registry {
    held: Held,
    /// Whether the object that answers `/v2/` was seen to, so that it is
    /// seen to once and not for each image that is published.
    pinged: Cell<bool>,
}

/// How much a pull may fetch. A store, or an image in it, may say that an
/// image is of any size: a pull that would be more than these is
/// [`Error::TooLarge`], and is refused before the first blob is asked for.
///
/// ```
/// let mut limits = ooci::Limits::default();
/// limits.total = 2 * 1024 * 1024 * 1024;
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes one blob may be said to be.
    pub blob: u64,
    /// The most bytes that may be fetched in all: the manifests and the
    /// indexes that are read, and the blobs the layout does not have.
    pub total: u64,
    /// The most manifests, indexes and blobs the pull may be of, counting
    /// each once, and counting what the layout already has.
    pub objects: u64,
}

impl Default for Limits {
    /// 16 GiB a blob, and 64 GiB and 10 000 objects a pull.
    fn default() -> Limits {
        const GIB: u64 = 1024 * 1024 * 1024;
        Limits {
            blob: 16 * GIB,
            total: 64 * GIB,
            objects: 10_000,
        }
    }
}

impl Limits {
    /// No limits: whatever an image says it is is fetched.
    pub fn none() -> Limits {
        Limits {
            blob: u64::MAX,
            total: u64::MAX,
            objects: u64::MAX,
        }
    }
}

/// How an image is pulled.
///
/// ```
/// let mut options = ooci::PullOptions::default();
/// options.referrers = true;
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PullOptions {
    /// Which platforms of an index are pulled: all of them, where none are
    /// said.
    pub platforms: Platforms,
    /// How much may be fetched: [`Limits::default`], where nothing is said.
    pub limits: Limits,
    /// Whether what refers to the image is pulled with it: its signatures,
    /// and whatever else has it as its subject. It is not, where nothing is
    /// said.
    pub referrers: bool,
    /// The digest that what the reference names must have. A tag that names
    /// something else by now is [`Error::DigestMismatch`], and nothing is
    /// pulled. This is how an image that was verified is pulled by its tag:
    /// with the digest that was verified.
    pub expect: Option<Digest>,
}

impl Default for PullOptions {
    fn default() -> PullOptions {
        PullOptions {
            platforms: Platforms::All,
            limits: Limits::default(),
            referrers: false,
            expect: None,
        }
    }
}

/// How an image is published.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PublishOptions {
    /// Whether what refers to the image in the layout is published with it:
    /// its signatures, and whatever else has it as its subject. It is not,
    /// where nothing is said.
    pub referrers: bool,
    /// Other images of the store to look in for a blob that this one lacks
    /// there. A blob that one of them has, of the right size, is copied by
    /// the store and is not sent: a blob's key has the image's name in it,
    /// so images share nothing unless it is copied. None are looked in,
    /// where nothing is said.
    pub copy_from: Vec<Name>,
}

/// One pull: what it is of, what it may fetch, and what it has counted.
struct Pull<'a> {
    registry: &'a Registry,
    reference: &'a Reference,
    which: &'a Platforms,
    into: &'a Layout,
    limits: &'a Limits,
    /// What was counted already, so that it is counted once.
    seen: BTreeSet<Digest>,
    /// The blobs that are to be fetched.
    blobs: Vec<Descriptor>,
    objects: u64,
    total: u64,
}

impl Pull<'_> {
    fn over(&self, limit: u64, of: &'static str) -> Error {
        Error::TooLarge {
            what: format!("the image {}", self.reference),
            limit,
            of,
        }
    }

    /// Count one more object.
    fn object(&mut self) -> Result<()> {
        self.objects += 1;
        match self.objects > self.limits.objects {
            true => Err(self.over(self.limits.objects, "objects")),
            false => Ok(()),
        }
    }

    /// Count `size` more bytes that are to be fetched.
    fn bytes(&mut self, size: u64) -> Result<()> {
        self.total = self.total.saturating_add(size);
        match self.total > self.limits.total {
            true => Err(self.over(self.limits.total, "bytes")),
            false => Ok(()),
        }
    }

    /// Count what `document` names. The manifests an index names are read
    /// here, and added to the layout, and what they name is counted in
    /// turn: the blobs are only counted, and are fetched when all of them
    /// have been.
    fn survey(&mut self, document: &Document, depth: usize) -> Result<()> {
        match document.body() {
            Body::Manifest(manifest) => {
                for blob in std::iter::once(&manifest.config).chain(&manifest.layers) {
                    if !self.seen.insert(blob.digest.clone()) {
                        continue;
                    }
                    self.object()?;
                    if blob.size > self.limits.blob {
                        return Err(Error::TooLarge {
                            what: format!("the blob {} of {}", blob.digest, self.reference),
                            limit: self.limits.blob,
                            of: "bytes",
                        });
                    }
                    if self.into.size(&blob.digest)? != Some(blob.size) {
                        self.bytes(blob.size)?;
                        self.blobs.push(blob.clone());
                    }
                }
            }
            Body::Index(index) => {
                let what = || format!("the index {}", document.digest());
                if depth >= INDEX_DEPTH_MAX {
                    let why = format!("indexes are more than {INDEX_DEPTH_MAX} deep");
                    return Err(Error::InvalidManifest(what(), why));
                }
                let wanted: Vec<&Descriptor> = index
                    .manifests
                    .iter()
                    .filter(|entry| self.which.wants(entry))
                    .collect();
                if wanted.is_empty() && *self.which != Platforms::All {
                    return Err(Error::NoMatchingPlatform(what()));
                }
                for entry in wanted {
                    if !self.seen.insert(entry.digest.clone()) {
                        continue;
                    }
                    self.object()?;
                    let child = self.child(entry)?;
                    self.survey(&child, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    /// The manifest or the index that `entry` of an index names: the
    /// layout's, where it has it, and the store's otherwise, which is then
    /// added to the layout.
    fn child(&mut self, entry: &Descriptor) -> Result<Document> {
        let pointer = Pointer::Digest(entry.digest.clone());
        let key = key(manifest_key(self.reference.name(), &pointer))?;
        if let Ok(document) = self.into.document(&entry.digest) {
            agrees(&key, &document, entry)?;
            return Ok(document);
        }
        self.bytes(entry.size)?;
        let document = self
            .registry
            .document(&key, Some(&entry.digest), Some(entry.size))?
            .ok_or_else(|| Error::MissingContent(key.to_string(), "the store".to_string()))?;
        agrees(&key, &document, entry)?;
        self.into.add_document(&document)?;
        Ok(document)
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.held {
            Held::Store(_) => "Registry(read and written)",
            Held::Source(_) => "Registry(read)",
        })
    }
}

/// Takes the bytes of an object into memory, up to a limit.
struct Capped {
    bytes: Vec<u8>,
    limit: u64,
    over: bool,
}

impl Capped {
    fn new(limit: u64) -> Capped {
        Capped {
            bytes: Vec::new(),
            limit,
            over: false,
        }
    }
}

impl Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.bytes.len() + bytes.len()) as u64 > self.limit {
            self.over = true;
            return Err(io::Error::other("more bytes than are taken"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What publishing an image sends, in the order it is sent.
#[derive(Default)]
struct Plan {
    blobs: Vec<Descriptor>,
    /// Manifests and indexes, each after what it names.
    documents: Vec<Document>,
    seen: BTreeSet<Digest>,
}

fn key_of(text: String) -> Result<ObjectKey> {
    key(text)
}

fn key(text: String) -> Result<ObjectKey> {
    Ok(ObjectKey::new(text)?)
}

/// What is said of a manifest, an index or a list of what refers to an
/// image besides `meta`: the digest of its bytes, as metadata. What serves
/// a bucket can send it as the header `Docker-Content-Digest`, which a
/// bucket does not send and one client asks for.
fn digested(meta: Meta, bytes: &[u8]) -> Meta {
    meta.with(DIGEST_METADATA, Digest::of(bytes).to_string())
}

fn immutable(media_type: &str) -> Meta {
    Meta::of(media_type).cache_control(CACHE_IMMUTABLE)
}

fn mutable(media_type: &str) -> Meta {
    Meta::of(media_type).cache_control(CACHE_MUTABLE)
}

/// That `document` is what `descriptor` says it is: of its size and of its
/// media type. Its digest was checked when it was read.
pub(crate) fn agrees(what: &str, document: &Document, descriptor: &Descriptor) -> Result<()> {
    if document.descriptor().size != descriptor.size {
        return Err(Error::SizeMismatch {
            what: what.to_string(),
            wanted: descriptor.size,
            found: document.descriptor().size,
        });
    }
    if document.media_type() != descriptor.media_type {
        return Err(Error::InvalidManifest(
            what.to_string(),
            format!(
                "it says it is {:?}, and what names it says {:?}",
                document.media_type(),
                descriptor.media_type
            ),
        ));
    }
    Ok(())
}

/// The tags of `list` that are tags, in order and each once. What is not
/// written as a tag is, and what is kept for what refers to an image, is
/// left out.
fn listed(list: TagList) -> Vec<Tag> {
    let tags: BTreeSet<Tag> = list
        .tags
        .iter()
        .filter_map(|tag| Tag::new(tag).ok())
        .collect();
    tags.into_iter().collect()
}

impl Registry {
    /// The registry in the store `url` names, to publish to and to pull
    /// from: `s3://bucket/path`, `gs://bucket/path`,
    /// `az://account/container/path`, `file:///path` or a path. The URL is
    /// of what holds `v2/`.
    ///
    /// # Errors
    ///
    /// What [`ostore::open`] gives.
    pub fn open(url: &str) -> Result<Registry> {
        Ok(Registry::new(ostore::open(url)?))
    }

    /// The registry in the store `url` names, to pull from: any that
    /// [`Registry::open`] takes, and `https://host/path`. The URL is of
    /// what holds `v2/`.
    ///
    /// # Errors
    ///
    /// What [`ostore::open_source`] gives.
    pub fn open_source(url: &str) -> Result<Registry> {
        Ok(Registry::reading(ostore::open_source(url)?))
    }

    /// The registry in `store`, to publish to and to pull from.
    pub fn new(store: Box<dyn Store>) -> Registry {
        let (held, pinged) = (Held::Store(store), Cell::new(false));
        Registry { held, pinged }
    }

    /// The registry in `source`, to pull from.
    pub fn reading(source: Box<dyn Source>) -> Registry {
        let (held, pinged) = (Held::Source(source), Cell::new(false));
        Registry { held, pinged }
    }

    fn source(&self) -> &dyn Source {
        match &self.held {
            Held::Store(store) => store.as_ref(),
            Held::Source(source) => source.as_ref(),
        }
    }

    pub(crate) fn store(&self) -> Result<&dyn Store> {
        match &self.held {
            Held::Store(store) => Ok(store.as_ref()),
            Held::Source(_) => Err(Error::ReadOnly),
        }
    }

    /// The object under `key`, of `limit` bytes at most, or nothing where
    /// there is none. Whether it was larger is said with it.
    fn small(&self, key: &ObjectKey, limit: u64) -> Result<Option<(Vec<u8>, bool)>> {
        let mut to = Capped::new(limit);
        match self.source().read(key, &mut to) {
            Ok(true) => Ok(Some((to.bytes, false))),
            Ok(false) => Ok(None),
            Err(_) if to.over => Ok(Some((to.bytes, true))),
            Err(error) => Err(error.into()),
        }
    }

    /// The manifest or the index under `key`, or nothing where there is
    /// none. It is checked against `digest` where one is given, and is of
    /// `size` bytes where a size is said.
    fn document(
        &self,
        key: &ObjectKey,
        digest: Option<&Digest>,
        size: Option<u64>,
    ) -> Result<Option<Document>> {
        if size.is_some_and(|size| size > MANIFEST_MAX) {
            return Err(too_large(key.to_string(), MANIFEST_MAX));
        }
        let Some((bytes, over)) = self.small(key, size.unwrap_or(MANIFEST_MAX))? else {
            return Ok(None);
        };
        match (over, size) {
            (true, Some(wanted)) => {
                return Err(Error::SizeMismatch {
                    what: key.to_string(),
                    wanted,
                    found: wanted + 1,
                });
            }
            (true, None) => return Err(too_large(key.to_string(), MANIFEST_MAX)),
            (false, Some(wanted)) if wanted != bytes.len() as u64 => {
                return Err(Error::SizeMismatch {
                    what: key.to_string(),
                    wanted,
                    found: bytes.len() as u64,
                });
            }
            (false, _) => {}
        }
        let found = Digest::of(&bytes);
        if digest.is_some_and(|digest| *digest != found) {
            return Err(Error::DigestMismatch {
                what: key.to_string(),
                wanted: digest.map(Digest::to_string).unwrap_or_default(),
                found: found.to_string(),
            });
        }
        Ok(Some(Document::parse(bytes)?))
    }

    /// The manifest or the index a reference names.
    pub(crate) fn named(&self, reference: &Reference) -> Result<Document> {
        let key = key(manifest_key(reference.name(), reference.pointer()))?;
        self.document(&key, reference.digest(), None)?
            .ok_or_else(|| Error::NotFound(reference.to_string()))
    }

    /// What `reference` names in the store, by its tag or by its digest: the
    /// bytes of a manifest or an index, and what names them. The media type
    /// is the one the bytes themselves say, and their digest is worked out
    /// here: a reference by digest is checked against it.
    ///
    /// # Errors
    ///
    /// - [`Error::NotFound`] where the store has nothing under the tag or
    ///   the digest.
    /// - [`Error::DigestMismatch`] where what is under a digest is not what
    ///   the digest names.
    /// - What [`Document::parse`] gives: a document that does not say its
    ///   media type is refused.
    pub fn resolve(&self, reference: &Reference) -> Result<(Descriptor, Vec<u8>)> {
        let document = self.named(reference)?;
        Ok((document.descriptor().clone(), document.into_bytes()))
    }

    /// Pull what `reference` names into the layout `into`, and give it the
    /// reference as its name there, within the limits that are there where
    /// none are said: [`Limits::default`]. See [`Registry::pull_within`].
    pub fn pull(
        &self,
        reference: &Reference,
        which: &Platforms,
        into: &Layout,
    ) -> Result<Descriptor> {
        let options = PullOptions {
            platforms: which.clone(),
            ..PullOptions::default()
        };
        self.pull_with(reference, into, &options)
    }

    /// Pull what `reference` names into the layout `into`, for the
    /// platforms `which`, fetching no more than `limits` allow. See
    /// [`Registry::pull_with`].
    pub fn pull_within(
        &self,
        reference: &Reference,
        which: &Platforms,
        into: &Layout,
        limits: &Limits,
    ) -> Result<Descriptor> {
        let options = PullOptions {
            platforms: which.clone(),
            limits: limits.clone(),
            ..PullOptions::default()
        };
        self.pull_with(reference, into, &options)
    }

    /// Pull what `reference` names into the layout `into`, and give it the
    /// reference as its name there. Of an index, the options say the
    /// platforms that are pulled: the index itself is kept whole, as the
    /// bytes it is.
    ///
    /// The manifests are read first, and what they say is counted against
    /// the limits before any blob is asked for: an image that is more than
    /// they allow is refused then. A blob is then fetched for no more bytes
    /// than its manifest says it is.
    ///
    /// With [`PullOptions::referrers`], what refers to the image is pulled
    /// as well, and counted with it: each manifest in the store's list of
    /// what refers to what the reference names, with its blobs. Each is
    /// listed in the layout's `index.json` with no name, and is found again
    /// with [`Layout::referrers`].
    ///
    /// Every manifest and blob is checked against its digest and its size as
    /// it is written, beside where it goes, and takes its name only when it
    /// is what was asked for. What the layout already has is not fetched
    /// again. The name is given last, when everything it leads to is there.
    ///
    /// Gives what names the manifest or the index that was pulled.
    ///
    /// # Errors
    ///
    /// - What [`Registry::resolve`] gives.
    /// - [`Error::TooLarge`] for an image of more objects or more bytes
    ///   than the limits allow, or with a blob that is said to be larger
    ///   than they allow. No blob has been asked for by then.
    /// - [`Error::DigestMismatch`] where the reference names something else
    ///   than [`PullOptions::expect`] says. Nothing is pulled.
    /// - [`Error::DigestMismatch`] and [`Error::SizeMismatch`] for what is
    ///   not what was said of it. What was pulled before it stays, and the
    ///   name is not given.
    /// - [`Error::MissingContent`] where the store lacks a part of the
    ///   image.
    /// - [`Error::NoMatchingPlatform`] where an index has no manifest for
    ///   any platform of [`Platforms::Only`].
    /// - [`Error::InvalidManifest`] for a manifest that is not of the media
    ///   type its index says, or for indexes inside indexes more than
    ///   [`INDEX_DEPTH_MAX`] deep.
    pub fn pull_with(
        &self,
        reference: &Reference,
        into: &Layout,
        options: &PullOptions,
    ) -> Result<Descriptor> {
        let document = self.named(reference)?;
        if let Some(expect) = options
            .expect
            .as_ref()
            .filter(|expect| *expect != document.digest())
        {
            return Err(Error::DigestMismatch {
                what: reference.to_string(),
                wanted: expect.to_string(),
                found: document.digest().to_string(),
            });
        }
        let mut pull = Pull {
            registry: self,
            reference,
            which: &options.platforms,
            into,
            limits: &options.limits,
            seen: BTreeSet::new(),
            blobs: Vec::new(),
            objects: 0,
            total: 0,
        };
        pull.object()?;
        pull.bytes(document.descriptor().size)?;
        pull.survey(&document, 0)?;
        let mut referrers = Vec::new();
        if options.referrers {
            for entry in self.referrers(reference.name(), document.digest())? {
                if !pull.seen.insert(entry.digest.clone()) {
                    continue;
                }
                pull.object()?;
                let referrer = pull.child(&entry)?;
                let subject = match referrer.body() {
                    Body::Manifest(manifest) => &manifest.subject,
                    Body::Index(index) => &index.subject,
                };
                if subject.as_ref().map(|subject| &subject.digest) != Some(document.digest()) {
                    let what = format!(
                        "{}, which is listed as referring to {reference}",
                        entry.digest
                    );
                    return Err(Error::InvalidManifest(what, "it does not".to_string()));
                }
                pull.survey(&referrer, 1)?;
                referrers.push(crate::sign::referring(&referrer));
            }
        }
        for blob in &pull.blobs {
            self.take_blob(reference.name(), blob, into)?;
        }
        into.add_document(&document)?;
        for referrer in &referrers {
            into.add_referrer(referrer)?;
        }
        into.set_ref(&reference.to_string(), document.descriptor())?;
        Ok(document.descriptor().clone())
    }

    /// Pull the blob `blob` names, for no more bytes than it is said to be.
    fn take_blob(&self, name: &Name, blob: &Descriptor, into: &Layout) -> Result<()> {
        let key = key(blob_key(name, &blob.digest))?;
        let mut staged = into.stage(blob.size)?;
        let source = self.source();
        let mut resumed = 0;
        let mut read = source.read(&key, &mut staged);
        loop {
            match read {
                Ok(true) => break,
                Ok(false) => {
                    return Err(Error::MissingContent(
                        key.to_string(),
                        "the store".to_string(),
                    ));
                }
                // more than was said: that is said when it is kept
                Err(_) if staged.over() => break,
                // the layout's own file could not be written
                Err(error) if staged.failed() => return Err(error.into()),
                // The store stopped part of the way. A blob does not
                // change, so it is read on from where it stopped: whatever
                // comes is checked against the digest all the same.
                Err(error) if error.code() == "io" && resumed < RESUMES => {
                    resumed += 1;
                    read = source.read_from(&key, staged.written(), &mut staged);
                }
                Err(error) => return Err(error.into()),
            }
        }
        staged.keep(&key, &blob.digest, Some(blob.size))?;
        Ok(())
    }

    /// Publish the image `what` of the layout `from` as `as_`.
    ///
    /// Blobs are sent first, then manifests and then indexes, each under its
    /// digest, and the tag last: a reader never finds a tag whose parts are
    /// missing. Before the tag, the object that answers `/v2/` is written
    /// if the store has none and can hold one: that is seen to once for a
    /// `Registry`. The tag is then added to the list of the image's tags. A
    /// reference by digest publishes under the digest alone, and writes no
    /// tag.
    ///
    /// What the store already has under a digest, of the right size, is not
    /// sent again, and neither is a tag that already is this image. Every
    /// object is checked against its digest before it is sent.
    ///
    /// Gives what names the manifest or the index that was published.
    ///
    /// # Errors
    ///
    /// - [`Error::ReadOnly`] for a registry that was opened to be read.
    /// - [`Error::NotFound`] where the layout has no image `what`.
    /// - [`Error::MissingContent`] where the layout lacks a part of the
    ///   image: every platform of an index is published.
    /// - [`Error::DigestMismatch`] and [`Error::SizeMismatch`] for a part
    ///   that is not what is said of it, or where `as_` is by a digest that
    ///   is not the image's. Nothing that names the part is then written:
    ///   no manifest, and no tag.
    /// - [`Error::Conflict`] where the list of tags was changed by another
    ///   writer [`TAG_LIST_TRIES`] times in a row. The image and its tag are
    ///   published, and the list lacks the tag: publishing again adds it.
    /// - [`Error::Unversioned`] where the store says no version of the
    ///   list.
    pub fn publish(&self, from: &Layout, what: Local<'_>, as_: &Reference) -> Result<Descriptor> {
        self.publish_with(from, what, as_, &PublishOptions::default())
    }

    /// Publish the image `what` of the layout `from` as `as_`, as
    /// [`Registry::publish`] does.
    ///
    /// With [`PublishOptions::referrers`], what refers to the image in the
    /// layout is published with it: each is sent as the image is, under its
    /// digest, and is then added to the store's list of what refers to the
    /// image, before the tag is written. So an image that was pulled with
    /// its signatures is published with them.
    ///
    /// # Errors
    ///
    /// As [`Registry::publish`], and [`Error::Conflict`] where the list of
    /// what refers to the image was changed by another writer
    /// [`TAG_LIST_TRIES`] times in a row.
    pub fn publish_with(
        &self,
        from: &Layout,
        what: Local<'_>,
        as_: &Reference,
        options: &PublishOptions,
    ) -> Result<Descriptor> {
        let store = self.store()?;
        let name = as_.name();
        let root = match what {
            Local::Digest(digest) => digest.clone(),
            Local::Named(named) => match from.find(named)? {
                Some(entry) => entry.digest,
                None => {
                    let within = from.root().display();
                    return Err(Error::NotFound(format!("{named:?} in {within}")));
                }
            },
        };
        if let Some(digest) = as_.digest().filter(|digest| **digest != root) {
            return Err(Error::DigestMismatch {
                what: format!("what is published as {as_}"),
                wanted: digest.to_string(),
                found: root.to_string(),
            });
        }
        let mut plan = Plan::default();
        Registry::plan(from, &root, None, 0, &mut plan)?;
        let Some(document) = plan.documents.last().cloned() else {
            return Err(Error::NotFound(root.to_string()));
        };
        let mut referrers = Vec::new();
        if options.referrers {
            for entry in from.referrers(&root)? {
                Registry::plan(from, &entry.digest, Some(&entry), 0, &mut plan)?;
                referrers.push(entry);
            }
        }

        for blob in &plan.blobs {
            let key = key(blob_key(name, &blob.digest))?;
            if store.size(&key)? == Size::Known(blob.size) {
                continue;
            }
            // what another image has is copied by the store, and is
            // trusted as what this image has is: by its size
            let mut copied = false;
            for other in options.copy_from.iter().filter(|other| *other != name) {
                let theirs = key_of(blob_key(other, &blob.digest))?;
                if store.size(&theirs)? == Size::Known(blob.size) && store.copy(&theirs, &key)? {
                    copied = true;
                    break;
                }
            }
            if copied {
                continue;
            }
            let path = from.blob_path(&blob.digest);
            let size = match from.verify(&blob.digest) {
                Err(Error::NotFound(path)) => {
                    let within = from.root().display().to_string();
                    return Err(Error::MissingContent(path, within));
                }
                found => found?,
            };
            if size != blob.size {
                return Err(Error::SizeMismatch {
                    what: path.display().to_string(),
                    wanted: blob.size,
                    found: size,
                });
            }
            store.write(&key, &path, &immutable(BLOB_MEDIA_TYPE))?;
        }
        for document in &plan.documents {
            self.send_document(store, name, document)?;
        }
        for referrer in &referrers {
            self.refer(store, name, &root, referrer)?;
        }
        self.ping(store)?;
        if let Some(tag) = as_.tag() {
            let key = key(manifest_key(name, as_.pointer()))?;
            // a tag that is these bytes and says their digest is not
            // written again: one that does not say it, as one that was
            // written before the digest was said, is
            let there = self.small(&key, MANIFEST_MAX)?;
            let same = there.is_some_and(|(bytes, over)| !over && bytes == document.bytes());
            if !(same && self.says_digest(&key, document.bytes())?) {
                let meta = digested(mutable(document.media_type()), document.bytes());
                send(store, &key, document.bytes(), &meta)?;
            }
            self.list(store, name, tag)?;
        }
        Ok(document.descriptor().clone())
    }

    /// The blobs, and then the manifests and indexes each after what it
    /// names, that the manifest or the index `digest` of `from` leads to.
    pub(crate) fn parts(
        from: &Layout,
        digest: &Digest,
    ) -> Result<(Vec<Descriptor>, Vec<Document>)> {
        let mut plan = Plan::default();
        Registry::plan(from, digest, None, 0, &mut plan)?;
        Ok((plan.blobs, plan.documents))
    }

    /// Publish the image `what` of the layout `from`, which is for one
    /// platform, as that platform of the tag `as_`. See
    /// [`Registry::add_platform_with`].
    pub fn add_platform(
        &self,
        from: &Layout,
        what: Local<'_>,
        as_: &Reference,
    ) -> Result<Descriptor> {
        self.add_platform_with(from, what, as_, &PublishOptions::default())
    }

    /// Publish the image `what` of the layout `from`, which is for one
    /// platform, as that platform of the tag `as_`: for where each platform
    /// is built by a runner of its own, and none of them has the others.
    ///
    /// The image is published under its digest, as [`Registry::publish`]
    /// does. Then the tag is read with its version, and written back as an
    /// index that has what it had and this image, on the condition that it
    /// is still that version: where another runner wrote it meanwhile, it
    /// is read again and the work is done over, so that neither undoes the
    /// other.
    ///
    /// - A tag that is not there becomes an index of this image alone.
    /// - A tag that is an index has this image added, or put in place of
    ///   the entry of the same platform: the same os, architecture and
    ///   variant. The manifests of the other platforms are not read, and
    ///   stay listed as they were.
    /// - The entries are in the order of their platforms, so the same
    ///   platforms are the same index whichever was added first.
    /// - A tag that is one image becomes an index of that image and this
    ///   one, or of this one alone where both are for one platform.
    ///
    /// The index is a new one, with a digest of its own: a signature of
    /// what the tag named before is not a signature of it.
    ///
    /// Gives what names the index the tag now is.
    ///
    /// # Errors
    ///
    /// As [`Registry::publish`], and:
    ///
    /// - [`Error::TagRequired`] where `as_` is by a digest.
    /// - [`Error::InvalidManifest`] where `what` is an index.
    /// - [`Error::Conflict`] where the tag was changed by another writer
    ///   [`TAG_LIST_TRIES`] times in a row. The image is in the store under
    ///   its digest, and the tag does not have it.
    /// - [`Error::Unversioned`] where the store says no version of the tag.
    pub fn add_platform_with(
        &self,
        from: &Layout,
        what: Local<'_>,
        as_: &Reference,
        options: &PublishOptions,
    ) -> Result<Descriptor> {
        let store = self.store()?;
        let Some(tag) = as_.tag() else {
            return Err(Error::TagRequired(as_.to_string()));
        };
        let name = as_.name();
        let digest = match what {
            Local::Digest(digest) => digest.clone(),
            Local::Named(named) => match from.find(named)? {
                Some(entry) => entry.digest,
                None => {
                    let within = from.root().display();
                    return Err(Error::NotFound(format!("{named:?} in {within}")));
                }
            },
        };
        // in its normal form, which is how it is written into the index
        let platform = from.platform_of(&digest)?.normalized();
        let pinned = Reference::by_digest(name.clone(), digest.clone());
        let mut entry = self.publish_with(from, Local::Digest(&digest), &pinned, options)?;
        entry.platform = Some(platform.clone());
        let entry = serde_json::to_value(&entry).map_err(|error| not_an_index(&error))?;

        let key = key_of(manifest_key(name, as_.pointer()))?;
        // the same platform: the same os, architecture and variant
        let same = |has: &Platform| has.same(&platform);
        for _ in 0..TAG_LIST_TRIES {
            let mut to = Capped::new(MANIFEST_MAX);
            let when = match store.read_versioned(&key, None, &mut to) {
                Err(_) if to.over => return Err(too_large(key.to_string(), MANIFEST_MAX)),
                Err(error) => return Err(error.into()),
                Ok(Got::Missing) => When::Absent,
                Ok(Got::Found(Some(version))) => When::Is(version),
                Ok(Got::Found(None) | Got::Unchanged) => {
                    return Err(Error::Unversioned(key.to_string()));
                }
            };
            let mut index = serde_json::json!({ "schemaVersion": 2 });
            let mut entries: Vec<serde_json::Value> = Vec::new();
            if when != When::Absent {
                let current = Document::parse(to.bytes.clone())?;
                match current.body() {
                    // what else an index has, and what its entries have,
                    // stays as it was
                    Body::Index(_) => {
                        index = serde_json::from_slice(&to.bytes)
                            .map_err(|error| not_an_index(&error))?;
                        entries = index["manifests"].as_array().cloned().unwrap_or_default();
                    }
                    // one image: which platform it is for is what its
                    // configuration says
                    Body::Manifest(manifest) => {
                        if manifest.config.size > MANIFEST_MAX {
                            return Err(too_large(key.to_string(), MANIFEST_MAX));
                        }
                        let config =
                            crate::sign::Content::envelope(&self.content(name), &manifest.config)?;
                        let what = format!("the configuration of {}", current.digest());
                        let mut old = current.descriptor().clone();
                        let has = crate::image::platform_of(&what, &config)?;
                        old.platform = Some(has.normalized());
                        entries.push(
                            serde_json::to_value(&old).map_err(|error| not_an_index(&error))?,
                        );
                    }
                }
            }
            let of_same = |has: &serde_json::Value| {
                let platform = serde_json::from_value::<Platform>(has["platform"].clone());
                platform.is_ok_and(|platform| same(&platform))
            };
            match entries.iter_mut().find(|has| of_same(has)) {
                Some(has) => *has = entry.clone(),
                None => entries.push(entry.clone()),
            }
            // in the order of their platforms, and written in one way, as
            // an index that is made in one go is
            let bytes =
                crate::image::index_of(index, entries).map_err(|error| not_an_index(&error))?;
            let index = Document::parse(bytes)?;
            if index.bytes() != to.bytes || !self.says_digest(&key, index.bytes())? {
                // under its digest first, and then the tag
                self.send_document(store, name, &index)?;
                let staged = staged(index.bytes())?;
                let meta = digested(mutable(index.media_type()), index.bytes());
                if store.write_if(&key, staged.path(), &when, &meta)? != Wrote::Written {
                    continue;
                }
            }
            self.list(store, name, tag)?;
            return Ok(index.descriptor().clone());
        }
        Err(Error::Conflict(key.to_string(), TAG_LIST_TRIES))
    }

    /// Write `bytes` as a blob of the image `name`, unless the store has it.
    pub(crate) fn send_blob(&self, store: &dyn Store, name: &Name, bytes: &[u8]) -> Result<()> {
        let key = key(blob_key(name, &Digest::of(bytes)))?;
        match store.size(&key)? == Size::Known(bytes.len() as u64) {
            true => Ok(()),
            false => send(store, &key, bytes, &immutable(BLOB_MEDIA_TYPE)),
        }
    }

    /// Write `document` under its digest, as a manifest or an index of the
    /// image `name`, unless the store has it.
    pub(crate) fn send_document(
        &self,
        store: &dyn Store,
        name: &Name,
        document: &Document,
    ) -> Result<()> {
        let pointer = Pointer::Digest(document.digest().clone());
        let key = key(manifest_key(name, &pointer))?;
        match store.size(&key)? == Size::Known(document.descriptor().size) {
            true => Ok(()),
            false => {
                let meta = digested(immutable(document.media_type()), document.bytes());
                send(store, &key, document.bytes(), &meta)
            }
        }
    }

    /// Whether the object under `key` says, as its metadata, that its
    /// digest is that of `bytes`. A store that keeps no metadata, as a
    /// directory, says nothing of any object.
    fn says_digest(&self, key: &ObjectKey, bytes: &[u8]) -> Result<bool> {
        let said = self.source().metadata(key)?.unwrap_or_default();
        Ok(said.get(DIGEST_METADATA) == Some(&Digest::of(bytes).to_string()))
    }

    /// What refers to the manifest or the index `digest` of the image
    /// `name`: the entries of the store's list of them, each with its kind
    /// and its annotations. The list is read from
    /// `referrers/sha256:<hex>`, and from the tag `sha256-<hex>` where that
    /// is not there. With neither, nothing refers to it.
    ///
    /// What is listed is not checked here: whoever reads a manifest that is
    /// listed checks it against its digest.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidManifest`] where the list is not an index, and what
    /// [`Document::parse`] gives.
    pub fn referrers(&self, name: &Name, digest: &Digest) -> Result<Vec<Descriptor>> {
        for text in [referrers_key(name, digest), referrers_tag_key(name, digest)] {
            let key = key(text)?;
            if let Some(document) = self.document(&key, None, None)? {
                return match document.body() {
                    Body::Index(index) => Ok(index.manifests.clone()),
                    Body::Manifest(_) => Err(not_a_list(&key)),
                };
            }
        }
        Ok(Vec::new())
    }

    /// Add `entry` to the list of what refers to the manifest or the index
    /// `subject` of the image `name`, if it is not in it, and see that the
    /// tag `sha256-<hex>` has the same list. The list is written on the
    /// condition that it is still the version that was read, as the list of
    /// tags is.
    pub(crate) fn refer(
        &self,
        store: &dyn Store,
        name: &Name,
        subject: &Digest,
        entry: &Descriptor,
    ) -> Result<()> {
        let list = key(referrers_key(name, subject))?;
        let tag = key(referrers_tag_key(name, subject))?;
        let meta = mutable(media_type::OCI_INDEX);
        let invalid =
            |error: serde_json::Error| Error::InvalidManifest(list.to_string(), error.to_string());
        let mut listed = false;
        for _ in 0..TAG_LIST_TRIES {
            let mut to = Capped::new(MANIFEST_MAX);
            let when = match store.read_versioned(&list, None, &mut to) {
                Err(_) if to.over => return Err(too_large(list.to_string(), MANIFEST_MAX)),
                Err(error) => return Err(error.into()),
                Ok(Got::Missing) => When::Absent,
                Ok(Got::Found(Some(version))) => When::Is(version),
                Ok(Got::Found(None) | Got::Unchanged) => {
                    return Err(Error::Unversioned(list.to_string()));
                }
            };
            // where there is no list and another tool wrote the tag, what
            // the tag has is what the list begins with
            let current = match when {
                When::Is(_) => Some(to.bytes),
                When::Absent => self
                    .small(&tag, MANIFEST_MAX)?
                    .filter(|(_, over)| !over)
                    .map(|(bytes, _)| bytes),
            };
            let mut index: serde_json::Value = match &current {
                None => serde_json::json!({
                    "schemaVersion": 2,
                    "mediaType": media_type::OCI_INDEX,
                    "manifests": [],
                }),
                Some(bytes) => {
                    if Document::parse(bytes.clone())?.as_index().is_none() {
                        return Err(not_a_list(&list));
                    }
                    serde_json::from_slice(bytes).map_err(invalid)?
                }
            };
            let entries = index["manifests"]
                .as_array_mut()
                .ok_or_else(|| not_a_list(&list))?;
            let has = entries
                .iter()
                .any(|has| has["digest"].as_str() == Some(entry.digest.as_str()));
            // a list that has the entry, and says its own digest, is as
            // it should be: one that does not say it is written again as
            // it is
            let mut bytes = current.unwrap_or_default();
            if has && when != When::Absent && self.says_digest(&list, &bytes)? {
                listed = true;
                break;
            }
            if !has || when == When::Absent {
                if !has {
                    entries.push(serde_json::to_value(entry).map_err(invalid)?);
                }
                bytes = serde_json::to_vec(&index).map_err(invalid)?;
            }
            if bytes.len() as u64 > MANIFEST_MAX {
                return Err(too_large(list.to_string(), MANIFEST_MAX));
            }
            let staged = staged(&bytes)?;
            let meta = digested(meta.clone(), &bytes);
            if store.write_if(&list, staged.path(), &when, &meta)? == Wrote::Written {
                listed = true;
                break;
            }
        }
        if !listed {
            return Err(Error::Conflict(list.to_string(), TAG_LIST_TRIES));
        }
        // The tag is given what the list has, and the list is then looked
        // at again: if another wrote it meanwhile, the tag may have what it
        // had before, and is given what it has now.
        for _ in 0..TAG_LIST_TRIES {
            let mut to = Capped::new(MANIFEST_MAX);
            let version = match store.read_versioned(&list, None, &mut to) {
                Err(_) if to.over => return Err(too_large(list.to_string(), MANIFEST_MAX)),
                Err(error) => return Err(error.into()),
                Ok(Got::Found(Some(version))) => version,
                Ok(_) => return Err(Error::Unversioned(list.to_string())),
            };
            let there = self.small(&tag, MANIFEST_MAX)?;
            let same = there.is_some_and(|(bytes, over)| !over && bytes == to.bytes);
            if !(same && self.says_digest(&tag, &to.bytes)?) {
                send(store, &tag, &to.bytes, &digested(meta.clone(), &to.bytes))?;
            }
            if store.read_versioned(&list, Some(&version), &mut io::sink())? == Got::Unchanged {
                return Ok(());
            }
        }
        Err(Error::Conflict(tag.to_string(), TAG_LIST_TRIES))
    }

    /// What the image `name` has in the store, for a signature of it to be
    /// read from.
    pub(crate) fn content<'a>(&'a self, name: &'a Name) -> Within<'a> {
        Within {
            registry: self,
            name,
        }
    }

    /// See that the object that answers `/v2/` is there, once: it is written
    /// if there is none. A store that cannot hold it, as a directory cannot,
    /// is left without it.
    fn ping(&self, store: &dyn Store) -> Result<()> {
        if self.pinged.get() {
            return Ok(());
        }
        let key = ObjectKey::folder(PING_KEY)?;
        if store.size(&key)? == Size::Missing {
            let staged = staged(PING_BODY.as_bytes())?;
            let meta = mutable(JSON_MEDIA_TYPE);
            // written or not, it is there: another put it there meanwhile
            match store.write_if(&key, staged.path(), &When::Absent, &meta) {
                Ok(Wrote::Written | Wrote::Conflict) => {}
                Err(error) if error.code() == "unsupported" => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.pinged.set(true);
        Ok(())
    }

    /// Whether the store has the object that answers `/v2/`, which a client
    /// asks for before anything else. A bucket that was published to has
    /// it. A directory never does: what serves one must answer `/v2/` with
    /// 200 itself. Over HTTPS, it is whether the server answers `/v2/`.
    pub fn has_ping(&self) -> Result<bool> {
        let key = ObjectKey::folder(PING_KEY)?;
        Ok(self.source().size(&key)? != Size::Missing)
    }

    /// Work out what publishing the manifest or the index `digest` of the
    /// layout sends: what it names, and then itself.
    fn plan(
        from: &Layout,
        digest: &Digest,
        entry: Option<&Descriptor>,
        depth: usize,
        plan: &mut Plan,
    ) -> Result<()> {
        if !plan.seen.insert(digest.clone()) {
            return Ok(());
        }
        let document = match from.document(digest) {
            // what an index names and the layout lacks is a part that is
            // missing: what was asked for and is not there is not found
            Err(Error::NotFound(path)) if entry.is_some() => {
                let within = from.root().display().to_string();
                return Err(Error::MissingContent(path, within));
            }
            found => found?,
        };
        if let Some(entry) = entry {
            agrees(
                &from.blob_path(digest).display().to_string(),
                &document,
                entry,
            )?;
        }
        match document.body() {
            Body::Manifest(manifest) => {
                for blob in std::iter::once(&manifest.config).chain(&manifest.layers) {
                    if plan.seen.insert(blob.digest.clone()) {
                        plan.blobs.push(blob.clone());
                    }
                }
            }
            Body::Index(index) => {
                if depth >= INDEX_DEPTH_MAX {
                    return Err(Error::InvalidManifest(
                        format!("the index {digest}"),
                        format!("indexes are more than {INDEX_DEPTH_MAX} deep"),
                    ));
                }
                for entry in &index.manifests {
                    Registry::plan(from, &entry.digest, Some(entry), depth + 1, plan)?;
                }
            }
        }
        plan.documents.push(document);
        Ok(())
    }

    /// Add `tag` to the list of the tags of `name`, if it is not in it. The
    /// list is written on the condition that it is still the version that
    /// was read, and is read again where it is not.
    fn list(&self, store: &dyn Store, name: &Name, tag: &Tag) -> Result<()> {
        let key = key(tags_key(name))?;
        for _ in 0..TAG_LIST_TRIES {
            let mut to = Capped::new(TAG_LIST_MAX);
            let when = match store.read_versioned(&key, None, &mut to) {
                Err(_) if to.over => return Err(too_large(key.to_string(), TAG_LIST_MAX)),
                Err(error) => return Err(error.into()),
                Ok(Got::Missing) => When::Absent,
                Ok(Got::Found(Some(version))) => When::Is(version),
                Ok(Got::Found(None) | Got::Unchanged) => {
                    return Err(Error::Unversioned(key.to_string()));
                }
            };
            let mut tags = match when {
                When::Absent => Vec::new(),
                When::Is(_) => listed(parsed(&key, &to.bytes)?),
            };
            if tags.contains(tag) {
                return Ok(());
            }
            tags.push(tag.clone());
            tags.sort();
            let list = TagList {
                name: name.to_string(),
                tags: tags.iter().map(Tag::to_string).collect(),
            };
            let bytes = serde_json::to_vec(&list)
                .map_err(|error| Error::InvalidTagList(key.to_string(), error.to_string()))?;
            let staged = staged(&bytes)?;
            let meta = mutable(JSON_MEDIA_TYPE);
            if store.write_if(&key, staged.path(), &when, &meta)? == Wrote::Written {
                return Ok(());
            }
        }
        Err(Error::Conflict(key.to_string(), TAG_LIST_TRIES))
    }

    /// The tags of the image `name`, in order: what its list of tags has,
    /// but for what is not written as a tag is, and what is kept for what
    /// refers to an image. An image with no list has no tags.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidTagList`] where the list is not one, and
    /// [`Error::TooLarge`] where it is more than [`TAG_LIST_MAX`] bytes.
    pub fn tags(&self, name: &Name) -> Result<Vec<Tag>> {
        let key = key(tags_key(name))?;
        match self.small(&key, TAG_LIST_MAX)? {
            None => Ok(Vec::new()),
            Some((_, true)) => Err(too_large(key.to_string(), TAG_LIST_MAX)),
            Some((bytes, false)) => Ok(listed(parsed(&key, &bytes)?)),
        }
    }
}

/// An index that could not be written as one.
fn not_an_index(error: &serde_json::Error) -> Error {
    Error::InvalidManifest("the index of a tag".to_string(), error.to_string())
}

/// What is under `key` is not a list of what refers to an image.
fn not_a_list(key: &ObjectKey) -> Error {
    let why = "it is not an index of what refers to an image";
    Error::InvalidManifest(key.to_string(), why.to_string())
}

/// The objects of one image of a registry.
pub(crate) struct Within<'a> {
    registry: &'a Registry,
    name: &'a Name,
}

impl crate::sign::Content for Within<'_> {
    fn referrers(&self, digest: &Digest) -> Result<Vec<Descriptor>> {
        self.registry.referrers(self.name, digest)
    }

    fn manifest(&self, entry: &Descriptor) -> Result<Document> {
        let pointer = Pointer::Digest(entry.digest.clone());
        let key = key(manifest_key(self.name, &pointer))?;
        let document = self
            .registry
            .document(&key, Some(&entry.digest), Some(entry.size))?
            .ok_or_else(|| Error::MissingContent(key.to_string(), "the store".to_string()))?;
        agrees(&key, &document, entry)?;
        Ok(document)
    }

    fn envelope(&self, blob: &Descriptor) -> Result<Vec<u8>> {
        let key = key(blob_key(self.name, &blob.digest))?;
        let wrong = |found: u64| Error::SizeMismatch {
            what: key.to_string(),
            wanted: blob.size,
            found,
        };
        let bytes = match self.registry.small(&key, blob.size)? {
            None => {
                return Err(Error::MissingContent(
                    key.to_string(),
                    "the store".to_string(),
                ));
            }
            Some((_, true)) => return Err(wrong(blob.size + 1)),
            Some((bytes, false)) if bytes.len() as u64 != blob.size => {
                return Err(wrong(bytes.len() as u64));
            }
            Some((bytes, false)) => bytes,
        };
        let found = Digest::of(&bytes);
        match found == blob.digest {
            true => Ok(bytes),
            false => Err(Error::DigestMismatch {
                what: key.to_string(),
                wanted: blob.digest.to_string(),
                found: found.to_string(),
            }),
        }
    }
}

/// The list of tags that `bytes`, the object under `key`, are.
fn parsed(key: &ObjectKey, bytes: &[u8]) -> Result<TagList> {
    let bad = |why: String| Error::InvalidTagList(key.to_string(), why);
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| bad(error.to_string()))?;
    if !value.is_object() {
        return Err(bad("it is not a JSON object".to_string()));
    }
    serde_json::from_value(value).map_err(|error| bad(error.to_string()))
}

/// A file that holds `bytes`, for a store to be handed: it is removed when
/// it is dropped.
fn staged(bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let dir = std::env::temp_dir();
    let mut file = tempfile::NamedTempFile::new().map_err(io_at(&dir))?;
    let path = file.path().to_path_buf();
    file.write_all(bytes).map_err(io_at(&path))?;
    file.flush().map_err(io_at(&path))?;
    Ok(file)
}

/// Write `bytes` under `key`.
fn send(store: &dyn Store, key: &ObjectKey, bytes: &[u8], meta: &Meta) -> Result<()> {
    let staged = staged(bytes)?;
    Ok(store.write(key, staged.path(), meta)?)
}
