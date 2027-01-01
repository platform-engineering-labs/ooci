//! Resolving paths against the symbolic links of an image.
//!
//! Modern base images often have directories that are symbolic links, such as
//! `bin -> usr/bin` and `lib -> usr/lib`. A layer that puts `lib/libfoo.so`
//! on top of such a base would create a directory `lib/` and replace the link
//! when the image is unpacked. [`Paths`] reads the symbolic links of a base
//! image once and resolves where a path leads before entries are made.

use crate::{Digest, Error, Layout, Result, layer::check_path, tar};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The most symbolic links followed while resolving one path: 40, as Linux
/// does (`MAXSYMLINKS`). More than this is [`Error::SymlinkLoop`].
pub const SYMLINK_MAX: usize = 40;

/// The symbolic links of an image, to resolve where paths lead in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paths {
    /// Clean path from the root of the image -> raw symlink target.
    links: BTreeMap<String, String>,
}

/// Whether `inner` is `outer`, or is inside `outer`.
fn within(inner: &str, outer: &str) -> bool {
    outer.is_empty()
        || inner == outer
        || (inner.starts_with(outer) && inner.as_bytes().get(outer.len()) == Some(&b'/'))
}

impl Paths {
    /// A path resolver from a map of symbolic links: each key is a path from
    /// the root of the image, and its value is the link's target.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidEntry`] for a key that is not a valid image path, or a
    /// target that is empty or contains NUL.
    pub fn new(links: BTreeMap<String, String>) -> Result<Paths> {
        for (path, target) in &links {
            check_path(path)?;
            if target.is_empty() || target.contains('\0') {
                return Err(Error::InvalidEntry(
                    path.clone(),
                    "the target of the link is empty, or has a NUL in it".to_string(),
                ));
            }
        }
        Ok(Paths { links })
    }

    /// The symbolic links of the image whose manifest is `manifest` in
    /// `layout`, read across all of its layers with whiteouts and
    /// replacements applied.
    ///
    /// Each layer is checked against its digest before it is read.
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidManifest`] where `manifest` is an index: paths are
    ///   read of the image of one platform.
    /// - [`Error::TooLarge`] for a layer of more than [`crate::LAYER_READ_MAX`]
    ///   bytes once uncompressed.
    /// - [`Error::InvalidLayer`] and [`Error::UnsupportedLayer`] for a layer
    ///   that cannot be read.
    pub fn of_image(layout: &Layout, manifest: &Digest) -> Result<Paths> {
        let document = layout.document(manifest)?;
        let image = document.as_manifest().ok_or_else(|| {
            let why = "it is an index: paths are read of the image of one platform";
            Error::InvalidManifest(manifest.to_string(), why.to_string())
        })?;
        let mut links: BTreeMap<String, String> = BTreeMap::new();
        for layer in &image.layers {
            let what = layout.blob_path(&layer.digest).display().to_string();
            let mut reader = tar::Reader::new(layout.open_layer(layer)?, what);
            let mut opaque_dirs: BTreeSet<String> = BTreeSet::new();
            let mut whiteouts: BTreeSet<String> = BTreeSet::new();
            // Last entry for a path within one layer wins: Some(target) for a
            // symlink, None for anything else.
            let mut entries: BTreeMap<String, (u8, Option<String>)> = BTreeMap::new();

            while let Some(entry) = reader.next()? {
                let Ok(name) = std::str::from_utf8(entry.name()) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let (dir, base) = match name.rsplit_once('/') {
                    Some((dir, base)) => (dir, base),
                    None => ("", name),
                };
                if base == ".wh..wh..opq" {
                    opaque_dirs.insert(dir.to_string());
                    continue;
                }
                if let Some(removed) = base.strip_prefix(".wh.") {
                    let removed = match dir.is_empty() {
                        true => removed.to_string(),
                        false => format!("{dir}/{removed}"),
                    };
                    whiteouts.insert(removed);
                    continue;
                }
                let target = if entry.kind == tar::SYMLINK {
                    std::str::from_utf8(&entry.link)
                        .ok()
                        .filter(|t| !t.is_empty())
                        .map(str::to_string)
                } else {
                    None
                };
                entries.insert(name.to_string(), (entry.kind, target));
            }
            reader.drain()?;

            // Apply whiteouts and opaque directories to what lower layers had,
            // before this layer's own entries (a whiteout in a layer hides
            // only what is below it).
            for dir in &opaque_dirs {
                links.retain(|path, _| !(within(path, dir) && path != dir));
            }
            for removed in &whiteouts {
                links.retain(|path, _| !within(path, removed));
            }
            // Any non-directory entry in this layer replaces a directory (and
            // any symlinks beneath it) from lower layers.
            for (path, (kind, _)) in &entries {
                if *kind != tar::DIRECTORY {
                    links.retain(|existing, _| !within(existing, path));
                }
            }
            for (path, (_, target)) in entries {
                match target {
                    Some(target) => {
                        links.insert(path, target);
                    }
                    None => {
                        links.remove(&path);
                    }
                }
            }
        }
        Ok(Paths { links })
    }

    /// The symbolic links of the image: each path from the root of the image,
    /// and its raw target.
    pub fn links(&self) -> &BTreeMap<String, String> {
        &self.links
    }

    /// Resolve every symbolic link along `path`, including its final name.
    /// `path` is from the root of the image, with or without a leading `/`.
    ///
    /// Returns the clean path from the root of the image, or `""` where the
    /// path resolves to the root itself.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidEntry`] for a path that is empty, ends with `/`, has a
    /// NUL, or has an empty, `.` or `..` part; [`Error::SymlinkLoop`] if
    /// resolving follows more than [`SYMLINK_MAX`] symbolic links.
    pub fn resolve(&self, path: &str) -> Result<String> {
        self.walk(path, true)
    }

    /// Resolve every symbolic link in the parent directories of `path`,
    /// leaving its final name as it is. `path` is from the root of the image,
    /// with or without a leading `/`.
    ///
    /// Use this for regular files and symlinks being placed on top of a base
    /// image (so `lib/libfoo.so` becomes `usr/lib/libfoo.so` when `lib ->
    /// usr/lib`, while `etc/localtime` stays `etc/localtime` even if it is
    /// currently a symlink). Use [`Paths::resolve`] for directories.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidEntry`] for an invalid path; [`Error::SymlinkLoop`] if
    /// resolving follows more than [`SYMLINK_MAX`] symbolic links.
    pub fn resolve_parent(&self, path: &str) -> Result<String> {
        self.walk(path, false)
    }

    fn walk(&self, raw: &str, follow_leaf: bool) -> Result<String> {
        let clean = raw.trim_start_matches('/');
        check_path(clean)?;
        let mut resolved: Vec<String> = Vec::new();
        let mut pending: VecDeque<String> = clean.split('/').map(str::to_string).collect();
        let mut followed: usize = 0;

        while let Some(part) = pending.pop_front() {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                resolved.pop();
                continue;
            }
            let is_leaf = pending.is_empty();
            let candidate = match resolved.is_empty() {
                true => part.clone(),
                false => format!("{}/{part}", resolved.join("/")),
            };
            if (!is_leaf || follow_leaf)
                && let Some(target) = self.links.get(&candidate)
            {
                followed += 1;
                if followed > SYMLINK_MAX {
                    return Err(Error::SymlinkLoop(clean.to_string()));
                }
                if target.starts_with('/') {
                    resolved.clear();
                }
                for piece in target.split('/').rev() {
                    if !piece.is_empty() {
                        pending.push_front(piece.to_string());
                    }
                }
                continue;
            }
            resolved.push(part);
        }
        Ok(resolved.join("/"))
    }
}
