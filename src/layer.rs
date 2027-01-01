//! A layer made from entries, and a file read out of the layers of an
//! image.
//!
//! A layer is the same bytes for the same entries, whoever makes it and
//! when. Nothing is read from a filesystem's metadata, and nothing of the
//! machine gets in: what the caller says of an entry is what the layer says.

use crate::{
    Descriptor, Digest, Error, Hasher, Layout, Result,
    error::{io_at, too_large},
    tar,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// The media type of a layer that is not compressed.
pub const LAYER_MEDIA_TYPE: &str = "application/vnd.oci.image.layer.v1.tar";
/// The media type of a layer that is compressed with gzip.
pub const LAYER_GZIP_MEDIA_TYPE: &str = "application/vnd.oci.image.layer.v1.tar+gzip";
/// The media type of a layer that is compressed with zstd.
pub const LAYER_ZSTD_MEDIA_TYPE: &str = "application/vnd.oci.image.layer.v1.tar+zstd";
/// The level a zstd layer is compressed at.
const ZSTD_LEVEL: i32 = 3;
/// The most bytes of a layer that somebody else made that are read, once
/// they are no longer compressed: 64 GiB. A few bytes of compressed data
/// can be very many, and a layer that is more than this is
/// [`Error::TooLarge`].
pub const LAYER_READ_MAX: u64 = 64 * 1024 * 1024 * 1024;

/// The mode of a directory that no entry names, and is there because
/// something is in it.
const IMPLIED_MODE: u32 = 0o755;

enum What<'a> {
    Directory,
    File { size: u64, from: Box<dyn Read + 'a> },
    Symlink(String),
    HardLink(String),
    Whiteout,
    Opaque,
}

/// One thing in a layer: a path inside the image, and what is there.
///
/// The path is from the root of the image, with `/` between its parts and
/// none before the first: `usr/bin/app`. Its owner is the user 0 and the
/// group 0 unless another is said, and its time is the layer's unless it
/// has one of its own.
pub struct Entry<'a> {
    path: String,
    what: What<'a>,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: Option<u64>,
}

impl std::fmt::Debug for Entry<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.what {
            What::Directory => "a directory".to_string(),
            What::File { size, .. } => format!("a file of {size} bytes"),
            What::Symlink(target) => format!("a link to {target:?}"),
            What::HardLink(target) => format!("a hard link to {target:?}"),
            What::Whiteout => "a whiteout".to_string(),
            What::Opaque => "an opaque directory".to_string(),
        };
        write!(f, "Entry({:?}, {kind}, {:o})", self.path, self.mode)
    }
}

impl<'a> Entry<'a> {
    fn new(path: impl Into<String>, what: What<'a>, mode: u32) -> Entry<'a> {
        Entry {
            path: path.into(),
            what,
            mode,
            uid: 0,
            gid: 0,
            mtime: None,
        }
    }

    /// A directory. `mode` is its permission bits, with setuid, setgid and
    /// sticky: `0o755`.
    pub fn directory(path: impl Into<String>, mode: u32) -> Entry<'a> {
        Entry::new(path, What::Directory, mode)
    }

    /// A regular file of `size` bytes, which are read from `from` when the
    /// layer is written, and not before: a file is not held in memory.
    pub fn file(path: impl Into<String>, mode: u32, size: u64, from: impl Read + 'a) -> Entry<'a> {
        let from = Box::new(from);
        Entry::new(path, What::File { size, from }, mode)
    }

    /// A symbolic link to `target`, which is written as it is given and is
    /// not checked. Its mode is `0o777`, as a link's is.
    pub fn symlink(path: impl Into<String>, target: impl Into<String>) -> Entry<'a> {
        Entry::new(path, What::Symlink(target.into()), 0o777)
    }

    /// A hard link to the regular file at `target`, which is a path of the
    /// same layer that is before this one in the order of the layer. It is
    /// the same file, so it has the file's mode, owner and time.
    pub fn hard_link(path: impl Into<String>, target: impl Into<String>) -> Entry<'a> {
        Entry::new(path, What::HardLink(target.into()), 0)
    }

    /// A whiteout that hides `path` from layers below. In the tar it is
    /// written as an empty regular file named `.wh.<name>` beside `path`,
    /// with mode `0` and owner `0:0`.
    pub fn whiteout(path: impl Into<String>) -> Entry<'a> {
        Entry::new(path, What::Whiteout, 0)
    }

    /// An opaque whiteout that hides everything layers below have inside
    /// `dir`. `dir` may be `""` for the root of the image. In the tar it is
    /// written as an empty regular file named `.wh..wh..opq` inside `dir`,
    /// with mode `0` and owner `0:0`.
    pub fn opaque(dir: impl Into<String>) -> Entry<'a> {
        Entry::new(dir, What::Opaque, 0)
    }

    /// The same, owned by the user `uid` and the group `gid`.
    pub fn owner(mut self, uid: u32, gid: u32) -> Entry<'a> {
        (self.uid, self.gid) = (uid, gid);
        self
    }

    /// The same, last changed `seconds` after the Unix epoch.
    pub fn mtime(mut self, seconds: u64) -> Entry<'a> {
        self.mtime = Some(seconds);
        self
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// An entry for everything in the directory `dir` on disk, with paths
    /// from it: its directories, its files and its symbolic links. Each is
    /// owned by `uid` and `gid`, and has no time of its own.
    ///
    /// From the disk come the names, the contents, the targets of links,
    /// and the permission bits, which is where it says a file is run.
    /// Nothing else does: not who owns a file there, not when it was
    /// changed, and not whether two names are one file. A file is opened
    /// when the layer is written.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidEntry`] for a name that is not UTF-8, and for what
    /// is neither a directory, a file nor a link: a device, a socket.
    pub fn from_directory(dir: &Path, uid: u32, gid: u32) -> Result<Vec<Entry<'static>>> {
        fn walk(
            dir: &Path,
            within: &str,
            owner: (u32, u32),
            found: &mut Vec<Entry<'static>>,
        ) -> Result<()> {
            for entry in fs::read_dir(dir).map_err(io_at(dir))? {
                let entry = entry.map_err(io_at(dir))?;
                let on_disk = entry.path();
                let bad =
                    |why: &str| Error::InvalidEntry(on_disk.display().to_string(), why.to_string());
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(|| bad("its name is not UTF-8"))?;
                let path = match within.is_empty() {
                    true => name.to_string(),
                    false => format!("{within}/{name}"),
                };
                let about = fs::symlink_metadata(&on_disk).map_err(io_at(&on_disk))?;
                let kind = about.file_type();
                let entry = if kind.is_dir() {
                    walk(&on_disk, &path, owner, found)?;
                    Entry::directory(path, bits(&about, 0o755))
                } else if kind.is_file() {
                    let from = Lazy::At(on_disk.clone());
                    Entry::file(path, bits(&about, 0o644), about.len(), from)
                } else if kind.is_symlink() {
                    let target = fs::read_link(&on_disk).map_err(io_at(&on_disk))?;
                    let target = target
                        .to_str()
                        .ok_or_else(|| bad("its target is not UTF-8"))?;
                    Entry::symlink(path, target)
                } else {
                    return Err(bad("it is neither a directory, a file nor a link"));
                };
                found.push(entry.owner(owner.0, owner.1));
            }
            Ok(())
        }
        let mut found = Vec::new();
        walk(dir, "", (uid, gid), &mut found)?;
        Ok(found)
    }
}

/// The permission bits of what `about` is of, with setuid, setgid and
/// sticky. Where a filesystem has none, `otherwise`.
fn bits(about: &fs::Metadata, otherwise: u32) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = otherwise;
        about.permissions().mode() & 0o7777
    }
    #[cfg(not(unix))]
    {
        let _ = about;
        otherwise
    }
}

/// A file that is opened when it is first read.
enum Lazy {
    At(PathBuf),
    Open(File),
}

impl Read for Lazy {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if let Lazy::At(path) = self {
            *self = Lazy::Open(File::open(&*path)?);
        }
        match self {
            Lazy::Open(file) => file.read(to),
            Lazy::At(_) => Ok(0),
        }
    }
}

/// That `path` is a path inside an image: parts with `/` between them, none
/// of them empty, `.` or `..`, with no `/` at either end and no NUL.
pub(crate) fn check_path(path: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::InvalidEntry(path.to_string(), why.to_string()));
    if path.is_empty() {
        return bad("the path is empty");
    }
    if path.starts_with('/') {
        return bad("the path is from the root of the image, and does not begin with /");
    }
    if path.contains('\0') {
        return bad("the path has a NUL in it");
    }
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return bad("a part of the path is empty, . or ..");
    }
    Ok(())
}

/// Refuse any path component that starts with `.wh.`, so whiteouts are only
/// written through [`Entry::whiteout`] and [`Entry::opaque`].
fn check_no_whiteout(path: &str) -> Result<()> {
    if path.split('/').any(|part| part.starts_with(".wh.")) {
        return Err(Error::InvalidEntry(
            path.to_string(),
            "a name that begins with .wh. is a whiteout: use Entry::whiteout or Entry::opaque"
                .to_string(),
        ));
    }
    Ok(())
}

/// Write `entries` as a layer to `to`: a tar, not compressed, whose SHA-256
/// is the layer's `diff_id`. An entry with no time of its own has `mtime`,
/// in seconds after the Unix epoch.
///
/// The entries are written in the order of their paths as bytes, whatever
/// order they are given in, so a directory is before what is in it. A
/// directory that no entry names and that something is in is written as
/// one of mode `0o755`, owned by the user 0 and the group 0, with the
/// layer's time. The dialect of tar is set out in `Design.md`.
///
/// # Errors
///
/// - [`Error::InvalidEntry`] for a path that is empty, begins or ends with
///   `/`, or has a part that is empty, `.` or `..`; for a name that begins
///   with `.wh.` (use [`Entry::whiteout`] or [`Entry::opaque`] instead);
///   for a mode with more than its twelve bits; and for a link to nothing.
/// - [`Error::DuplicateEntry`] for a path that is given twice.
/// - [`Error::NotADirectory`] for what is in something that is not a
///   directory.
/// - [`Error::InvalidHardLink`] for a hard link to what is not a regular
///   file of the layer, or to one that is not before it in the order.
/// - [`Error::SizeMismatch`] for a file whose contents are more or fewer
///   bytes than it was said to be.
pub fn write_layer(entries: Vec<Entry<'_>>, mtime: u64, to: &mut dyn Write) -> Result<()> {
    struct Item<'a> {
        tar_path: String,
        entry: Entry<'a>,
    }

    let mut items: Vec<Item<'_>> = Vec::with_capacity(entries.len());
    for entry in entries {
        let bad = |why: &str| Error::InvalidEntry(entry.path.clone(), why.to_string());
        let tar_path = match &entry.what {
            What::Whiteout => {
                check_path(&entry.path)?;
                check_no_whiteout(&entry.path)?;
                match entry.path.rsplit_once('/') {
                    Some((dir, name)) => format!("{dir}/.wh.{name}"),
                    None => format!(".wh.{}", entry.path),
                }
            }
            What::Opaque => {
                if !entry.path.is_empty() {
                    check_path(&entry.path)?;
                    check_no_whiteout(&entry.path)?;
                    format!("{}/.wh..wh..opq", entry.path)
                } else {
                    ".wh..wh..opq".to_string()
                }
            }
            _ => {
                check_path(&entry.path)?;
                check_no_whiteout(&entry.path)?;
                entry.path.clone()
            }
        };
        if entry.mode > 0o7777 {
            return Err(bad(
                "its mode has more than permission bits, setuid, setgid and sticky",
            ));
        }
        match &entry.what {
            What::Symlink(target) if target.is_empty() || target.contains('\0') => {
                return Err(bad("the target of the link is empty, or has a NUL in it"));
            }
            What::HardLink(target) => check_path(target).map_err(|_| {
                let why = "it is not a path of the layer";
                Error::InvalidHardLink(entry.path.clone(), format!("{target:?}: {why}"))
            })?,
            _ => {}
        }
        items.push(Item { tar_path, entry });
    }
    items.sort_by(|a, b| a.tar_path.as_bytes().cmp(b.tar_path.as_bytes()));
    if let Some(twice) = items
        .windows(2)
        .find(|pair| pair[0].tar_path == pair[1].tar_path)
    {
        return Err(Error::DuplicateEntry(twice[0].tar_path.clone()));
    }

    // what is given, by its tar path, and the directories that are not given
    // and have something in them
    let given: BTreeMap<&str, &Entry<'_>> = items
        .iter()
        .map(|item| (item.tar_path.as_str(), &item.entry))
        .collect();
    let mut implied: BTreeSet<String> = BTreeSet::new();
    for item in &items {
        let mut path = item.tar_path.as_str();
        while let Some((parent, _)) = path.rsplit_once('/') {
            match given.get(parent) {
                Some(above) if matches!(above.what, What::Directory) => {}
                Some(_) => {
                    return Err(Error::NotADirectory(
                        item.tar_path.clone(),
                        parent.to_string(),
                    ));
                }
                None => {
                    implied.insert(parent.to_string());
                }
            }
            path = parent;
        }
    }
    // a hard link is to a regular file that is written before it, and has
    // what that file has
    let mut links: BTreeMap<String, (u32, u32, u32, u64)> = BTreeMap::new();
    for item in &items {
        let What::HardLink(target) = &item.entry.what else {
            continue;
        };
        let bad =
            |why: &str| Error::InvalidHardLink(item.tar_path.clone(), format!("{target:?}: {why}"));
        let file = match given.get(target.as_str()) {
            Some(file) if matches!(file.what, What::File { .. }) => file,
            Some(_) => return Err(bad("it is not a regular file")),
            None => return Err(bad("it is not in the layer")),
        };
        if target.as_bytes() >= item.tar_path.as_bytes() {
            return Err(bad("it is not before the link in the order of the layer"));
        }
        let said = (file.mode, file.uid, file.gid, file.mtime.unwrap_or(mtime));
        links.insert(item.tar_path.clone(), said);
    }
    drop(given);

    let written =
        |error: io::Error| Error::Io(io::Error::new(error.kind(), format!("the layer: {error}")));
    let mut implied = implied.into_iter().peekable();
    let directory = |path: &str, to: &mut dyn Write| {
        let header = tar::Header {
            path: &format!("{path}/"),
            kind: tar::DIRECTORY,
            mode: IMPLIED_MODE,
            uid: 0,
            gid: 0,
            size: 0,
            mtime,
            link: "",
        };
        tar::header(to, &header).map_err(written)
    };
    for item in items {
        let entry = item.entry;
        // the directories that are not given and are before it
        while let Some(path) = implied.next_if(|path| path.as_bytes() < item.tar_path.as_bytes()) {
            directory(&path, to)?;
        }
        let linked = links.get(&item.tar_path);
        let (mode, uid, gid, time) = match linked {
            Some(said) => *said,
            None => match entry.what {
                What::Whiteout | What::Opaque => (0, 0, 0, entry.mtime.unwrap_or(mtime)),
                _ => (
                    entry.mode,
                    entry.uid,
                    entry.gid,
                    entry.mtime.unwrap_or(mtime),
                ),
            },
        };
        let with_slash = format!("{}/", item.tar_path);
        let (kind, path, size, link) = match &entry.what {
            What::Directory => (tar::DIRECTORY, with_slash.as_str(), 0, ""),
            What::File { size, .. } => (tar::FILE, item.tar_path.as_str(), *size, ""),
            What::Symlink(target) => (tar::SYMLINK, item.tar_path.as_str(), 0, target.as_str()),
            What::HardLink(target) => (tar::HARD_LINK, item.tar_path.as_str(), 0, target.as_str()),
            What::Whiteout | What::Opaque => (tar::FILE, item.tar_path.as_str(), 0, ""),
        };
        let header = tar::Header {
            path,
            kind,
            mode,
            uid,
            gid,
            size,
            mtime: time,
            link,
        };
        tar::header(to, &header).map_err(written)?;
        if let What::File { size, mut from } = entry.what {
            let read = |error: io::Error| {
                Error::Io(io::Error::new(
                    error.kind(),
                    format!("{}: {error}", entry.path),
                ))
            };
            let wrong = |found: u64| Error::SizeMismatch {
                what: entry.path.clone(),
                wanted: size,
                found,
            };
            let mut counted = Counted {
                to: &mut *to,
                failed: None,
            };
            let copied = match io::copy(&mut (&mut from).take(size), &mut counted) {
                Ok(copied) => copied,
                Err(error) => match counted.failed.take() {
                    Some(failed) => return Err(written(failed)),
                    None => return Err(read(error)),
                },
            };
            if copied != size {
                return Err(wrong(copied));
            }
            // and no more than that
            let mut more = [0u8; 1];
            loop {
                match from.read(&mut more) {
                    Ok(0) => break,
                    Ok(_) => return Err(wrong(size + 1)),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(read(error)),
                }
            }
            tar::pad(to, size).map_err(written)?;
        }
    }
    for path in implied {
        directory(&path, to)?;
    }
    tar::end(to).map_err(written)
}

/// Writes to what a layer is written to, and remembers an error of it, so
/// that it is not taken for an error of what the layer is read from.
struct Counted<'a> {
    to: &'a mut dyn Write,
    failed: Option<io::Error>,
}

impl Write for Counted<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.to.write_all(bytes) {
            Ok(()) => Ok(bytes.len()),
            Err(error) => {
                self.failed = Some(io::Error::new(error.kind(), error.to_string()));
                Err(error)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// How a layer is compressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    /// Not at all: the layer is the tar.
    None,
    /// With gzip.
    #[default]
    Gzip,
    /// With zstd.
    Zstd,
}

/// How a layer is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerOptions {
    /// How it is compressed: with gzip, where nothing is said.
    pub compression: Compression,
    /// The time of every entry that has none of its own, in seconds after
    /// the Unix epoch: the epoch itself, where nothing is said, so that a
    /// layer is the same bytes whenever it is made.
    pub mtime: u64,
}

/// A layer that is in a layout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Layer {
    /// What names the layer's blob, as a manifest names it.
    pub descriptor: Descriptor,
    /// The digest of the layer as it is before it is compressed, which is
    /// what an image's configuration names it by.
    pub diff_id: Digest,
}

/// Works out the digest of what passes to what is under it.
struct Hashing<W: Write> {
    hasher: Hasher,
    to: W,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.to.write(bytes)?;
        self.hasher.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Gives no more than a number of bytes of what is under it, and then says
/// that there are too many.
struct Limited<R: Read> {
    from: R,
    left: u64,
    what: String,
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(to)?;
        match self.left.checked_sub(read as u64) {
            Some(left) => {
                self.left = left;
                Ok(read)
            }
            None => Err(io::Error::other(too_large(
                format!("{}, once it is not compressed,", self.what),
                LAYER_READ_MAX,
            ))),
        }
    }
}

/// How a layer of the media type `media_type` is compressed, if it is a
/// layer that is read here.
fn compression(media_type: &str) -> Result<Compression> {
    match media_type {
        LAYER_MEDIA_TYPE
        | "application/vnd.oci.image.layer.nondistributable.v1.tar"
        | "application/vnd.docker.image.rootfs.diff.tar" => Ok(Compression::None),
        LAYER_GZIP_MEDIA_TYPE
        | "application/vnd.oci.image.layer.nondistributable.v1.tar+gzip"
        | "application/vnd.docker.image.rootfs.diff.tar.gzip"
        | "application/vnd.docker.image.rootfs.foreign.diff.tar.gzip" => Ok(Compression::Gzip),
        LAYER_ZSTD_MEDIA_TYPE | "application/vnd.oci.image.layer.nondistributable.v1.tar+zstd" => {
            Ok(Compression::Zstd)
        }
        other => Err(Error::UnsupportedLayer(other.to_string())),
    }
}

impl Layout {
    /// Make a layer of `entries`, and add it to the layout. It is written
    /// to the layout as it is made, with its digest and its `diff_id`
    /// worked out on the way, and takes its name when all of it is there.
    ///
    /// The tar is the one [`write_layer`] writes, and is the same bytes for
    /// the same entries wherever it is made: its digest is the `diff_id`.
    /// With gzip or zstd, the blob is the same bytes for the same entries
    /// as long as it is this library that compresses, at the version it is.
    ///
    /// # Errors
    ///
    /// What [`write_layer`] gives: nothing is then kept.
    pub fn add_layer(&self, entries: Vec<Entry<'_>>, options: &LayerOptions) -> Result<Layer> {
        let mut staged = self.stage(u64::MAX)?;
        let failed = |error: io::Error| io_at(self.root())(error);
        let diff_id = match options.compression {
            Compression::None => {
                let mut tar = Hashing {
                    hasher: Hasher::new(),
                    to: &mut staged,
                };
                write_layer(entries, options.mtime, &mut tar)?;
                tar.hasher.finish()
            }
            Compression::Gzip => {
                // nothing of the machine or of the day in the header: no
                // name, no time, and no operating system
                let gzip = flate2::GzBuilder::new()
                    .mtime(0)
                    .operating_system(255)
                    .write(&mut staged, flate2::Compression::new(6));
                let mut tar = Hashing {
                    hasher: Hasher::new(),
                    to: gzip,
                };
                write_layer(entries, options.mtime, &mut tar)?;
                tar.to.finish().map_err(failed)?;
                tar.hasher.finish()
            }
            Compression::Zstd => {
                let zstd =
                    zstd::stream::write::Encoder::new(&mut staged, ZSTD_LEVEL).map_err(failed)?;
                let mut tar = Hashing {
                    hasher: Hasher::new(),
                    to: zstd,
                };
                write_layer(entries, options.mtime, &mut tar)?;
                tar.to.finish().map_err(failed)?;
                tar.hasher.finish()
            }
        };
        let (digest, size) = staged.finish()?;
        let media_type = match options.compression {
            Compression::None => LAYER_MEDIA_TYPE,
            Compression::Gzip => LAYER_GZIP_MEDIA_TYPE,
            Compression::Zstd => LAYER_ZSTD_MEDIA_TYPE,
        };
        Ok(Layer {
            descriptor: Descriptor::new(media_type, digest, size),
            diff_id,
        })
    }

    /// A layer whose blob the layout already has, named by `descriptor`:
    /// its `diff_id` is worked out by reading it.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] and [`Error::DigestMismatch`] where the layout
    /// does not have the blob as it is named, [`Error::UnsupportedLayer`]
    /// for a layer that is neither a tar nor one compressed with gzip or
    /// zstd, and [`Error::TooLarge`] for more than [`LAYER_READ_MAX`]
    /// bytes.
    pub fn layer(&self, descriptor: &Descriptor) -> Result<Layer> {
        let mut from = self.open_layer(descriptor)?;
        let mut hasher = Hasher::new();
        let what = self.blob_path(&descriptor.digest).display().to_string();
        io::copy(&mut from, &mut hasher).map_err(|error| match error.downcast::<Error>() {
            Ok(inner) => inner,
            Err(error) => Error::Io(io::Error::new(error.kind(), format!("{what}: {error}"))),
        })?;
        Ok(Layer {
            descriptor: descriptor.clone(),
            diff_id: hasher.finish(),
        })
    }

    /// The layer that `descriptor` names, as the tar it is: checked against
    /// its digest first, and then read as what it is under its compression.
    pub(crate) fn open_layer(&self, descriptor: &Descriptor) -> Result<Box<dyn Read>> {
        let kind = compression(&descriptor.media_type)?;
        self.verify(&descriptor.digest)?;
        let path = self.blob_path(&descriptor.digest);
        let file = File::open(&path).map_err(io_at(&path))?;
        let from: Box<dyn Read> = match kind {
            Compression::None => Box::new(file),
            Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(file)),
            Compression::Zstd => {
                Box::new(zstd::stream::read::Decoder::new(file).map_err(io_at(&path))?)
            }
        };
        Ok(Box::new(Limited {
            from,
            left: LAYER_READ_MAX,
            what: path.display().to_string(),
        }))
    }

    /// The contents of the regular file at `path` in the image whose
    /// manifest is `manifest`, or nothing where the image has no such file.
    /// `path` is from the root of the image, with or without a `/` before
    /// it: `etc/passwd`.
    ///
    /// The layers are read from the top one down, and the first that says
    /// anything of the path is the one that is believed: the file itself,
    /// or that it was taken away, by a whiteout of it or of a directory it
    /// is in, or by something that is not a directory where one was. Each
    /// layer is checked against its digest before it is read. Links are not
    /// followed.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidManifest`] where `manifest` is an index: it is of
    ///   one platform's image that a file is read.
    /// - [`Error::NotAFile`] where what is at the path is a directory or a
    ///   link.
    /// - [`Error::TooLarge`] for a file of more than `most` bytes, and for
    ///   a layer of more than [`LAYER_READ_MAX`].
    /// - [`Error::InvalidLayer`] and [`Error::UnsupportedLayer`] for a
    ///   layer that cannot be read.
    pub fn read_file(&self, manifest: &Digest, path: &str, most: u64) -> Result<Option<Vec<u8>>> {
        let document = self.document(manifest)?;
        let image = document.as_manifest().ok_or_else(|| {
            let why = "it is an index: a file is read of the image of one platform";
            Error::InvalidManifest(manifest.to_string(), why.to_string())
        })?;
        let path = path.trim_start_matches('/');
        check_path(path)?;
        let target = path.as_bytes();
        // whether `inner` is `outer`, or is in it
        let within = |inner: &[u8], outer: &[u8]| {
            outer.is_empty()
                || inner == outer
                || (inner.starts_with(outer) && inner.get(outer.len()) == Some(&b'/'))
        };
        for layer in image.layers.iter().rev() {
            let what = self.blob_path(&layer.digest).display().to_string();
            let mut reader = tar::Reader::new(self.open_layer(layer)?, what);
            let (mut file, mut other, mut gone) = (None, false, false);
            while let Some(entry) = reader.next()? {
                let name = entry.name();
                if name == target {
                    // the last of a path in a layer is the one it has
                    (file, other) = (None, !entry.is_file());
                    if entry.is_file() {
                        if entry.size > most {
                            return Err(too_large(format!("{path} of {manifest}"), most));
                        }
                        let mut bytes = Vec::new();
                        reader.data(&mut bytes)?;
                        file = Some(bytes);
                    }
                    continue;
                }
                let (dir, base) = match name.iter().rposition(|byte| *byte == b'/') {
                    Some(at) => (&name[..at], &name[at + 1..]),
                    None => (&b""[..], name),
                };
                if base == b".wh..wh..opq" {
                    // everything that was in the directory is gone
                    gone |= within(target, dir) && target != dir;
                } else if let Some(removed) = base.strip_prefix(b".wh.") {
                    let removed = match dir.is_empty() {
                        true => removed.to_vec(),
                        false => [dir, b"/", removed].concat(),
                    };
                    gone |= within(target, &removed);
                } else if entry.kind != tar::DIRECTORY && within(target, name) {
                    // what is not a directory is where one was
                    gone = true;
                }
            }
            reader.drain()?;
            if let Some(bytes) = file {
                return Ok(Some(bytes));
            }
            if other {
                return Err(Error::NotAFile(format!("{path} of {manifest}")));
            }
            if gone {
                return Ok(None);
            }
        }
        Ok(None)
    }
}
