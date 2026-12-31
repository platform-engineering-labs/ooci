//! An OCI image layout: what an image is on a filesystem.
//!
//! A directory with a file `oci-layout` that says it is one, an `index.json`
//! that lists the images in it, and each manifest, index, configuration and
//! layer as a file `blobs/sha256/<hex>` named by the digest of its bytes.

use crate::{
    Descriptor, Digest, Document, Error, Hasher, Result, error::io_at, error::too_large,
    model::MANIFEST_MAX, model::media_type,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

/// The annotation of an entry of `index.json` that is the name the image is
/// given in the layout.
pub const REF_NAME: &str = "org.opencontainers.image.ref.name";

const OCI_LAYOUT: &str = "oci-layout";
const INDEX_JSON: &str = "index.json";
/// The version of the layout that is written, and the only one that is
/// read.
const VERSION: &str = "1.0.0";

/// An OCI image layout in a directory.
#[derive(Clone, Debug)]
pub struct Layout {
    root: PathBuf,
}

/// What `oci-layout` holds.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    image_layout_version: String,
}

/// What is read of `index.json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    schema_version: Option<u64>,
    #[serde(default)]
    manifests: Vec<Descriptor>,
}

/// What is at `path`.
enum Found {
    Nothing,
    File(u64),
    Directory,
    /// A symbolic link, or what is neither a file nor a directory.
    Other,
}

fn found(path: &Path) -> Result<Found> {
    match fs::symlink_metadata(path) {
        Ok(about) if about.file_type().is_file() => Ok(Found::File(about.len())),
        Ok(about) if about.file_type().is_dir() => Ok(Found::Directory),
        Ok(_) => Ok(Found::Other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Found::Nothing),
        Err(error) => Err(io_at(path)(error)),
    }
}

impl Layout {
    /// Make a layout in the directory `root`, with no images in it. The
    /// directory is made if it is not there. One that is a layout already is
    /// opened as it is.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLayout`] for a directory that has something in it
    /// and is not a layout, and what [`Layout::open`] gives.
    pub fn create(root: impl Into<PathBuf>) -> Result<Layout> {
        let layout = Layout { root: root.into() };
        let root = &layout.root;
        if !matches!(found(&root.join(OCI_LAYOUT))?, Found::Nothing) {
            return Layout::open(root.clone());
        }
        fs::create_dir_all(root).map_err(io_at(root))?;
        if fs::read_dir(root).map_err(io_at(root))?.next().is_some() {
            return Err(layout.bad("the directory has something in it, and no oci-layout"));
        }
        layout.blobs()?;
        let index = json!({
            "schemaVersion": 2,
            "mediaType": media_type::OCI_INDEX,
            "manifests": [],
        });
        layout.place(INDEX_JSON, index.to_string().as_bytes())?;
        let marker = json!({ "imageLayoutVersion": VERSION });
        layout.place(OCI_LAYOUT, marker.to_string().as_bytes())?;
        Ok(layout)
    }

    /// The layout in the directory `root`.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLayout`] for a directory that is not one: with no
    /// `oci-layout` of version 1.0.0 or no `index.json`, or where one of
    /// them, `blobs` or `blobs/sha256` is a symbolic link.
    pub fn open(root: impl Into<PathBuf>) -> Result<Layout> {
        let layout = Layout { root: root.into() };
        let marker = layout.root.join(OCI_LAYOUT);
        let Found::File(_) = found(&marker)? else {
            return Err(layout.bad("it has no file oci-layout"));
        };
        let marker: Marker = layout.object("oci-layout", &layout.small(&marker)?)?;
        if marker.image_layout_version != VERSION {
            return Err(layout.bad(&format!(
                "its version is {:?}, and not {VERSION:?}",
                marker.image_layout_version
            )));
        }
        layout.index()?;
        for dir in ["blobs", "blobs/sha256"] {
            if matches!(
                found(&layout.root.join(dir))?,
                Found::File(_) | Found::Other
            ) {
                return Err(layout.bad(&format!("{dir} is not a directory")));
            }
        }
        Ok(layout)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn bad(&self, why: &str) -> Error {
        Error::InvalidLayout(self.root.display().to_string(), why.to_string())
    }

    /// The file at `path`, which is no larger than a manifest may be.
    fn small(&self, path: &Path) -> Result<Vec<u8>> {
        let file = File::open(path).map_err(io_at(path))?;
        let mut bytes = Vec::new();
        file.take(MANIFEST_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(io_at(path))?;
        match bytes.len() as u64 > MANIFEST_MAX {
            true => Err(too_large(path.display().to_string(), MANIFEST_MAX)),
            false => Ok(bytes),
        }
    }

    /// What the file `name` of the layout holds, which is a JSON object.
    fn object<T: serde::de::DeserializeOwned>(&self, name: &str, bytes: &[u8]) -> Result<T> {
        let bad = |why: &dyn std::fmt::Display| self.bad(&format!("{name}: {why}"));
        let value: Value = serde_json::from_slice(bytes).map_err(|error| bad(&error))?;
        if !value.is_object() {
            return Err(bad(&"it is not a JSON object"));
        }
        serde_json::from_value(value).map_err(|error| bad(&error))
    }

    /// The directory the blobs are in, made if it is not there.
    fn blobs(&self) -> Result<PathBuf> {
        let mut dir = self.root.clone();
        for part in ["blobs", "sha256"] {
            dir.push(part);
            match found(&dir)? {
                Found::Directory => {}
                Found::Nothing => fs::create_dir(&dir).map_err(io_at(&dir))?,
                Found::File(_) | Found::Other => {
                    return Err(self.bad(&format!("{} is not a directory", dir.display())));
                }
            }
        }
        Ok(dir)
    }

    /// Put `bytes` in the file `name` of the layout's directory, whole or
    /// not at all.
    fn place(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.root.join(name);
        let mut staged = NamedTempFile::new_in(&self.root).map_err(io_at(&self.root))?;
        staged.write_all(bytes).map_err(io_at(&path))?;
        persist(staged, &path)
    }

    /// The images `index.json` lists.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLayout`] where `index.json` is not there, is a
    /// symbolic link, or is not an index, and [`Error::TooLarge`] where it
    /// is larger than a manifest may be.
    pub fn index(&self) -> Result<Vec<Descriptor>> {
        let path = self.root.join(INDEX_JSON);
        let Found::File(_) = found(&path)? else {
            return Err(self.bad("it has no file index.json"));
        };
        let listing: Listing = self.object(INDEX_JSON, &self.small(&path)?)?;
        match listing.schema_version {
            Some(2) => Ok(listing.manifests),
            _ => Err(self.bad("the schemaVersion of index.json is not 2")),
        }
    }

    /// What the image named `name` is: the first entry of `index.json`
    /// whose annotation `org.opencontainers.image.ref.name` is `name`.
    pub fn find(&self, name: &str) -> Result<Option<Descriptor>> {
        let named = |entry: &Descriptor| {
            entry
                .annotations
                .get(REF_NAME)
                .is_some_and(|has| has == name)
        };
        Ok(self.index()?.into_iter().find(named))
    }

    /// Where the blob whose digest is `digest` is, or would be.
    pub fn blob_path(&self, digest: &Digest) -> PathBuf {
        self.root.join("blobs/sha256").join(digest.hex())
    }

    /// The size of the blob whose digest is `digest`, or nothing where the
    /// layout has none. Its bytes are not read.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLayout`] where what is under the blob's name is not
    /// a file: a symbolic link is not followed.
    pub fn size(&self, digest: &Digest) -> Result<Option<u64>> {
        let path = self.blob_path(digest);
        match found(&path)? {
            Found::Nothing => Ok(None),
            Found::File(size) => Ok(Some(size)),
            Found::Directory | Found::Other => {
                Err(self.bad(&format!("{} is not a file", path.display())))
            }
        }
    }

    /// Read the blob whose digest is `digest` and check that it is what its
    /// name says. Gives its size.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] where the layout has none, and
    /// [`Error::DigestMismatch`] where its bytes are others.
    pub fn verify(&self, digest: &Digest) -> Result<u64> {
        let path = self.blob_path(digest);
        if self.size(digest)?.is_none() {
            return Err(Error::NotFound(path.display().to_string()));
        }
        let mut file = File::open(&path).map_err(io_at(&path))?;
        let mut hasher = Hasher::new();
        let size = io::copy(&mut file, &mut hasher).map_err(io_at(&path))?;
        let found = hasher.finish();
        match found == *digest {
            true => Ok(size),
            false => Err(Error::DigestMismatch {
                what: path.display().to_string(),
                wanted: digest.to_string(),
                found: found.to_string(),
            }),
        }
    }

    /// The manifest or the index whose digest is `digest`, checked against
    /// it.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] where the layout has none,
    /// [`Error::DigestMismatch`] where its bytes are others, and what
    /// [`Document::parse`] gives.
    pub fn document(&self, digest: &Digest) -> Result<Document> {
        let path = self.blob_path(digest);
        if self.size(digest)?.is_none() {
            return Err(Error::NotFound(path.display().to_string()));
        }
        let document = Document::parse(self.small(&path)?)?;
        match document.digest() == digest {
            true => Ok(document),
            false => Err(Error::DigestMismatch {
                what: path.display().to_string(),
                wanted: digest.to_string(),
                found: document.digest().to_string(),
            }),
        }
    }

    /// Add the blob whose digest is `digest`, read from `from`. It is
    /// written beside where it goes, and takes its name only once all of it
    /// has been read and is what the digest says. Gives its size.
    ///
    /// # Errors
    ///
    /// [`Error::DigestMismatch`] where what was read is not what the digest
    /// names: nothing is then kept.
    pub fn add_blob(&self, digest: &Digest, from: &mut dyn Read) -> Result<u64> {
        let mut staged = self.stage(u64::MAX)?;
        let path = self.blob_path(digest);
        io::copy(from, &mut staged).map_err(io_at(&path))?;
        let what = path.display().to_string();
        staged.keep(&what, digest, None)
    }

    /// Add `bytes`, which are a manifest or an index, under their digest.
    /// Gives what names them.
    ///
    /// # Errors
    ///
    /// What [`Document::parse`] gives: what is not a manifest or an index
    /// is not added.
    pub fn add_manifest(&self, bytes: &[u8]) -> Result<Descriptor> {
        let document = Document::parse(bytes.to_vec())?;
        self.add_document(&document)?;
        Ok(document.descriptor().clone())
    }

    /// Add a manifest or an index that was read and checked.
    pub(crate) fn add_document(&self, document: &Document) -> Result<()> {
        let mut staged = self.stage(u64::MAX)?;
        let path = self.blob_path(document.digest());
        staged.write_all(document.bytes()).map_err(io_at(&path))?;
        staged.keep(&path.display().to_string(), document.digest(), None)?;
        Ok(())
    }

    /// Give what `descriptor` names the name `name` in the layout: an entry
    /// of `index.json` with the annotation
    /// `org.opencontainers.image.ref.name`. An entry that had the name
    /// before is taken out, and the others stay as they were.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidRefName`] for a name that is empty, and
    /// [`Error::MissingContent`] where the layout does not have what
    /// `descriptor` names.
    pub fn set_ref(&self, name: &str, descriptor: &Descriptor) -> Result<()> {
        if name.is_empty() {
            return Err(Error::InvalidRefName(name.to_string()));
        }
        if self.size(&descriptor.digest)?.is_none() {
            return Err(Error::MissingContent(
                descriptor.digest.to_string(),
                self.root.display().to_string(),
            ));
        }
        self.index()?;
        let path = self.root.join(INDEX_JSON);
        let invalid = |error: serde_json::Error| self.bad(&format!("index.json: {error}"));
        let mut index: Value = serde_json::from_slice(&self.small(&path)?).map_err(invalid)?;
        let mut entry = serde_json::to_value(descriptor).map_err(invalid)?;
        entry["annotations"][REF_NAME] = Value::from(name);
        let entries = index
            .get_mut("manifests")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| self.bad("index.json has no manifests"))?;
        entries.retain(|entry| entry["annotations"][REF_NAME].as_str() != Some(name));
        entries.push(entry);
        self.place(INDEX_JSON, index.to_string().as_bytes())
    }

    /// What refers to the manifest or the index `digest`: each manifest or
    /// index that `index.json` lists and that the layout has, whose
    /// `subject` is that digest. Each is given with its kind and its
    /// annotations, as a store's list of what refers to an image has it.
    ///
    /// An image layout has no list of what refers to what: this is how a
    /// signature that was pulled with an image is found again.
    pub fn referrers(&self, digest: &Digest) -> Result<Vec<Descriptor>> {
        let mut found: Vec<Descriptor> = Vec::new();
        for entry in self.index()? {
            // what is listed and is not there, or is no manifest, refers
            // to nothing
            let Ok(document) = self.document(&entry.digest) else {
                continue;
            };
            let subject = match document.body() {
                crate::Body::Manifest(manifest) => &manifest.subject,
                crate::Body::Index(index) => &index.subject,
            };
            let refers = subject
                .as_ref()
                .is_some_and(|subject| subject.digest == *digest);
            if refers && !found.iter().any(|has| has.digest == entry.digest) {
                found.push(crate::sign::referring(&document));
            }
        }
        Ok(found)
    }

    /// List what `descriptor` names in `index.json`, with no name, unless
    /// it is listed: so that what refers to an image is found again.
    pub(crate) fn add_referrer(&self, descriptor: &Descriptor) -> Result<()> {
        if self
            .index()?
            .iter()
            .any(|entry| entry.digest == descriptor.digest)
        {
            return Ok(());
        }
        let path = self.root.join(INDEX_JSON);
        let invalid = |error: serde_json::Error| self.bad(&format!("index.json: {error}"));
        let mut index: Value = serde_json::from_slice(&self.small(&path)?).map_err(invalid)?;
        let entry = serde_json::to_value(descriptor).map_err(invalid)?;
        index
            .get_mut("manifests")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| self.bad("index.json has no manifests"))?
            .push(entry);
        self.place(INDEX_JSON, index.to_string().as_bytes())
    }

    /// A file beside the blobs, to write one to before it takes its name.
    /// No more than `limit` bytes are taken.
    pub(crate) fn stage(&self, limit: u64) -> Result<Staged> {
        let dir = self.blobs()?;
        let file = tempfile::Builder::new()
            .prefix(".ooci-")
            .tempfile_in(&dir)
            .map_err(io_at(&dir))?;
        Ok(Staged {
            dir,
            file,
            hasher: Hasher::new(),
            written: 0,
            limit,
            over: None,
            failed: false,
        })
    }
}

/// Give the file `staged` the name `path`: synced, readable by everybody
/// and writable by its owner, as an object of a store in a directory is.
fn persist(staged: NamedTempFile, path: &Path) -> Result<()> {
    staged.as_file().sync_all().map_err(io_at(path))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o644))
            .map_err(io_at(path))?;
    }
    staged
        .persist(path)
        .map_err(|error| io_at(path)(error.error))?;
    Ok(())
}

/// A blob that is being written, under a name that is not a blob's. It
/// works out the digest of what it is given as it is given it. If it is
/// dropped and not kept, the file is removed.
pub(crate) struct Staged {
    dir: PathBuf,
    file: NamedTempFile,
    hasher: Hasher,
    written: u64,
    limit: u64,
    /// How many bytes there were when more than the limit were given.
    over: Option<u64>,
    /// Whether writing the file failed.
    failed: bool,
}

impl Staged {
    /// How many bytes it has been given.
    pub(crate) fn written(&self) -> u64 {
        self.written
    }

    /// Whether it was given more bytes than its limit.
    pub(crate) fn over(&self) -> bool {
        self.over.is_some()
    }

    /// Whether writing the file failed.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Give the file the name of the blob whose digest is `digest`, if it
    /// is that blob, and of `size` bytes where a size is said. `what` is
    /// what an error says was read. Gives its size.
    pub(crate) fn keep(mut self, what: &str, digest: &Digest, size: Option<u64>) -> Result<u64> {
        let wrong = |found: u64| Error::SizeMismatch {
            what: what.to_string(),
            wanted: size.unwrap_or(self.limit),
            found,
        };
        if let Some(found) = self.over {
            return Err(wrong(found));
        }
        if size.is_some_and(|size| size != self.written) {
            return Err(wrong(self.written));
        }
        let found = std::mem::take(&mut self.hasher).finish();
        if found != *digest {
            return Err(Error::DigestMismatch {
                what: what.to_string(),
                wanted: digest.to_string(),
                found: found.to_string(),
            });
        }
        persist(self.file, &self.dir.join(digest.hex()))?;
        Ok(self.written)
    }
}

impl Staged {
    /// Give the file the name of the blob it is, whatever that is: its
    /// digest is the one that was worked out as it was written. Gives the
    /// digest and the size.
    pub(crate) fn finish(mut self) -> Result<(Digest, u64)> {
        let digest = std::mem::take(&mut self.hasher).finish();
        persist(self.file, &self.dir.join(digest.hex()))?;
        Ok((digest, self.written))
    }
}

impl Write for Staged {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let after = self.written.saturating_add(bytes.len() as u64);
        if after > self.limit {
            self.over = Some(after);
            return Err(io::Error::other("more bytes than were said"));
        }
        if let Err(error) = self.file.write_all(bytes) {
            self.failed = true;
            return Err(error);
        }
        self.hasher.update(bytes);
        self.written = after;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl crate::sign::Content for Layout {
    fn referrers(&self, digest: &Digest) -> Result<Vec<Descriptor>> {
        Layout::referrers(self, digest)
    }

    fn manifest(&self, entry: &Descriptor) -> Result<Document> {
        let path = self.blob_path(&entry.digest).display().to_string();
        let document = match self.document(&entry.digest) {
            Err(Error::NotFound(path)) => {
                return Err(Error::MissingContent(path, self.root.display().to_string()));
            }
            found => found?,
        };
        crate::registry::agrees(&path, &document, entry)?;
        Ok(document)
    }

    fn envelope(&self, blob: &Descriptor) -> Result<Vec<u8>> {
        self.small_blob(blob)
    }
}

impl Layout {
    /// The blob that `blob` names, which is no larger than a manifest may
    /// be, checked against its digest and its size.
    pub(crate) fn small_blob(&self, blob: &Descriptor) -> Result<Vec<u8>> {
        let path = self.blob_path(&blob.digest);
        let what = path.display().to_string();
        match self.size(&blob.digest)? {
            None => return Err(Error::MissingContent(what, self.root.display().to_string())),
            Some(found) if found != blob.size => {
                return Err(Error::SizeMismatch {
                    what,
                    wanted: blob.size,
                    found,
                });
            }
            Some(_) => {}
        }
        let bytes = self.small(&path)?;
        let found = Digest::of(&bytes);
        match found == blob.digest {
            true => Ok(bytes),
            false => Err(Error::DigestMismatch {
                what,
                wanted: blob.digest.to_string(),
                found: found.to_string(),
            }),
        }
    }
}
