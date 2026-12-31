//! Images in an object store that is laid out as a registry.
//!
//! The objects are under the paths of the OCI distribution API, so that a
//! store that is served over HTTPS is a registry any OCI client pulls from,
//! with nothing running.

use crate::{
    Body, Descriptor, Digest, Document, Error, Layout, Name, Platforms, Pointer, Reference, Result,
    Tag, error::io_at, error::too_large, model::MANIFEST_MAX,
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

fn key(text: String) -> Result<ObjectKey> {
    Ok(ObjectKey::new(text)?)
}

fn immutable(media_type: &str) -> Meta {
    Meta::of(media_type).cache_control(CACHE_IMMUTABLE)
}

fn mutable(media_type: &str) -> Meta {
    Meta::of(media_type).cache_control(CACHE_MUTABLE)
}

/// That `document` is what `descriptor` says it is: of its size and of its
/// media type. Its digest was checked when it was read.
fn agrees(what: &str, document: &Document, descriptor: &Descriptor) -> Result<()> {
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

    fn store(&self) -> Result<&dyn Store> {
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
    fn named(&self, reference: &Reference) -> Result<Document> {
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
        self.pull_within(reference, which, into, &Limits::default())
    }

    /// Pull what `reference` names into the layout `into`, and give it the
    /// reference as its name there. Of an index, `which` says the platforms
    /// that are pulled: the index itself is kept whole, as the bytes it is.
    ///
    /// The manifests are read first, and what they say is counted against
    /// `limits` before any blob is asked for: an image that is more than
    /// they allow is refused then. A blob is then fetched for no more bytes
    /// than its manifest says it is.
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
    ///   than `limits` allow, or with a blob that is said to be larger than
    ///   they allow. No blob has been asked for by then.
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
    pub fn pull_within(
        &self,
        reference: &Reference,
        which: &Platforms,
        into: &Layout,
        limits: &Limits,
    ) -> Result<Descriptor> {
        let document = self.named(reference)?;
        let mut pull = Pull {
            registry: self,
            reference,
            which,
            into,
            limits,
            seen: BTreeSet::new(),
            blobs: Vec::new(),
            objects: 0,
            total: 0,
        };
        pull.object()?;
        pull.bytes(document.descriptor().size)?;
        pull.survey(&document, 0)?;
        for blob in &pull.blobs {
            self.take_blob(reference.name(), blob, into)?;
        }
        into.add_document(&document)?;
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
        self.plan(from, &root, None, 0, &mut plan)?;

        for blob in &plan.blobs {
            let key = key(blob_key(name, &blob.digest))?;
            if store.size(&key)? == Size::Known(blob.size) {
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
            let pointer = Pointer::Digest(document.digest().clone());
            let key = key(manifest_key(name, &pointer))?;
            if store.size(&key)? != Size::Known(document.descriptor().size) {
                send(
                    store,
                    &key,
                    document.bytes(),
                    &immutable(document.media_type()),
                )?;
            }
        }
        let Some(document) = plan.documents.last() else {
            return Err(Error::NotFound(root.to_string()));
        };
        self.ping(store)?;
        if let Some(tag) = as_.tag() {
            let key = key(manifest_key(name, as_.pointer()))?;
            let there = self.small(&key, MANIFEST_MAX)?;
            if !there.is_some_and(|(bytes, over)| !over && bytes == document.bytes()) {
                send(
                    store,
                    &key,
                    document.bytes(),
                    &mutable(document.media_type()),
                )?;
            }
            self.list(store, name, tag)?;
        }
        Ok(document.descriptor().clone())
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
        &self,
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
                    self.plan(from, &entry.digest, Some(entry), depth + 1, plan)?;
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
