//! A layout as one file: the tar that `docker load`, `podman load` and
//! Apple's `container image load` take, and the reading of one back.

use crate::{
    Body, Digest, Document, Entry, Error, Layout, Local, Platform, REF_NAME, Registry, Result,
    error::io_at, layer::write_layer, media_type, model::MANIFEST_MAX, tar,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
};

/// How a layout is written as a tar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SaveOptions {
    /// The platform that Docker's own loader is to load, of an index that
    /// is saved. That loader reads `manifest.json`, which names one image
    /// for one platform, and refuses a tar that has none: so with this an
    /// index is saved with a `manifest.json` for its manifest of this
    /// platform. With none, an index is saved without one, which is what
    /// podman and Apple's `container` load.
    pub docker: Option<Platform>,
}

/// The annotation of an entry of `index.json` that containerd, and Docker
/// with it, takes for the name an image is loaded as.
const CONTAINERD_NAME: &str = "io.containerd.image.name";

/// A name as Docker has one: with a tag, which is `latest` where the name
/// has none.
fn tagged(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or(name);
    match last.contains([':', '@']) {
        true => name.to_string(),
        false => format!("{name}:latest"),
    }
}

/// What Docker's own archive says of the image `document`, where it is an
/// image for one platform: where its configuration and its layers are.
fn legacy(document: &Document, name: Option<&str>) -> Option<Value> {
    let manifest = document.as_manifest()?;
    let blob = |digest: &Digest| format!("blobs/sha256/{}", digest.hex());
    let layers: Vec<String> = manifest
        .layers
        .iter()
        .map(|layer| blob(&layer.digest))
        .collect();
    let tags: Vec<String> = name.map(tagged).into_iter().collect();
    Some(json!({
        "Config": blob(&manifest.config.digest),
        "RepoTags": tags,
        "Layers": layers,
    }))
}

impl Layout {
    /// Write the layout to `to` as a tar: the image `what` alone, with
    /// everything it leads to, or everything the layout has where `what` is
    /// none.
    ///
    /// The tar is an OCI image layout: `oci-layout`, `index.json` and
    /// `blobs/sha256/<hex>`. Of one image, `index.json` lists that image
    /// alone, under the name it was asked for by, and what refers to it is
    /// left out. It is written as a layer is, so the same layout is the
    /// same bytes: every file is of mode `0o644` and every directory
    /// `0o755`, owned by the user 0 and the group 0, at the Unix epoch.
    ///
    /// For Docker's own loader, which reads another list, there is also a
    /// `manifest.json` that names the configuration and the layers of each
    /// image for one platform that has a name. An index has none there.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] where the layout has no image `what`,
    /// [`Error::MissingContent`] where it lacks a part of it, and
    /// [`Error::DigestMismatch`] for a blob that is not its digest.
    pub fn save(&self, what: Option<Local<'_>>, to: &mut dyn Write) -> Result<()> {
        self.save_with(what, &SaveOptions::default(), to)
    }

    /// Write the layout to `to` as a tar, as [`Layout::save`] does.
    ///
    /// With [`SaveOptions::docker`], an index that is saved has an entry in
    /// `manifest.json` as well: for its manifest of that platform, which is
    /// the one image that Docker's own loader then loads. The tar is still
    /// the whole index, for what loads one.
    ///
    /// # Errors
    ///
    /// As [`Layout::save`], and [`Error::NoMatchingPlatform`] where the
    /// index that is saved has no manifest for the platform.
    pub fn save_with(
        &self,
        what: Option<Local<'_>>,
        options: &SaveOptions,
        to: &mut dyn Write,
    ) -> Result<()> {
        // what Docker's own list says of `document`, which is the image
        // itself or, of an index, its manifest for the platform
        let listed =
            |document: &Document, name: Option<&str>, must: bool| -> Result<Option<Value>> {
                let (Body::Index(index), Some(platform)) = (document.body(), &options.docker)
                else {
                    return Ok(legacy(document, name));
                };
                let wanted = |entry: &&crate::Descriptor| {
                    let has = entry.platform.as_ref();
                    has.is_some_and(|has| platform.matches(has))
                };
                match index.manifests.iter().find(wanted) {
                    Some(entry) => Ok(legacy(&self.document(&entry.digest)?, name)),
                    None if must => {
                        let what = format!("the index {}", document.digest());
                        Err(Error::NoMatchingPlatform(what))
                    }
                    None => Ok(None),
                }
            };
        let within = || self.root().display().to_string();
        let mut entries: Vec<Entry<'_>> = Vec::new();
        let mut file = |path: String, bytes: Vec<u8>| {
            let size = bytes.len() as u64;
            entries.push(Entry::file(path, 0o644, size, Cursor::new(bytes)));
        };
        let mut blobs: Vec<Digest> = Vec::new();
        let mut loaded: Vec<Value> = Vec::new();
        match what {
            None => {
                let index = self.root().join("index.json");
                file(
                    "index.json".into(),
                    fs::read(&index).map_err(io_at(&index))?,
                );
                let dir = self.root().join("blobs/sha256");
                for entry in fs::read_dir(&dir).map_err(io_at(&dir))? {
                    let name = entry.map_err(io_at(&dir))?.file_name();
                    let digest = name.to_str().map(|hex| format!("sha256:{hex}"));
                    // what is not named as a blob is, as a file that was
                    // being written, is no part of the layout
                    if let Some(Ok(digest)) = digest.map(|text| Digest::new(&text)) {
                        blobs.push(digest);
                    }
                }
                for entry in self.index()? {
                    let name = entry.annotations.get(REF_NAME).map(String::as_str);
                    if let (Some(name), Ok(document)) = (name, self.document(&entry.digest)) {
                        loaded.extend(listed(&document, Some(name), false)?);
                    }
                }
            }
            Some(what) => {
                let (digest, name) = match what {
                    Local::Digest(digest) => (digest.clone(), None),
                    Local::Named(named) => match self.find(named)? {
                        Some(entry) => (entry.digest, Some(named)),
                        None => return Err(Error::NotFound(format!("{named:?} in {}", within()))),
                    },
                };
                let (parts, documents) = Registry::parts(self, &digest)?;
                let Some(document) = documents.last() else {
                    return Err(Error::NotFound(digest.to_string()));
                };
                let mut entry = document.descriptor().clone();
                if let Body::Manifest(_) = document.body() {
                    entry.platform = self.platform_of(&digest).ok();
                }
                if let Some(name) = name {
                    entry
                        .annotations
                        .insert(REF_NAME.to_string(), name.to_string());
                    entry
                        .annotations
                        .insert(CONTAINERD_NAME.to_string(), tagged(name));
                }
                let index = json!({
                    "schemaVersion": 2,
                    "mediaType": media_type::OCI_INDEX,
                    "manifests": [entry],
                });
                file("index.json".into(), index.to_string().into_bytes());
                loaded.extend(listed(document, name, true)?);
                blobs.extend(parts.into_iter().map(|blob| blob.digest));
                blobs.extend(documents.iter().map(|document| document.digest().clone()));
            }
        }
        file(
            "oci-layout".into(),
            br#"{"imageLayoutVersion":"1.0.0"}"#.to_vec(),
        );
        if !loaded.is_empty() {
            file(
                "manifest.json".into(),
                Value::from(loaded).to_string().into_bytes(),
            );
        }
        blobs.sort();
        blobs.dedup();
        for digest in &blobs {
            let size = match self.verify(digest) {
                Err(Error::NotFound(path)) => return Err(Error::MissingContent(path, within())),
                found => found?,
            };
            let path = self.blob_path(digest);
            let from = fs::File::open(&path).map_err(io_at(&path))?;
            let name = format!("blobs/sha256/{}", digest.hex());
            entries.push(Entry::file(name, 0o644, size, from));
        }
        write_layer(entries, 0, to)
    }

    /// Read a layout that is a tar, as [`Layout::save`] writes one and as
    /// Docker and podman save one, into the layout in the directory `dir`,
    /// which is made if it is not there.
    ///
    /// Every blob of the tar is added, checked against the digest its name
    /// says. Then each image that the tar's `index.json` lists is listed
    /// in the layout: one with a name is given that name, and takes it
    /// from whatever had it. Nothing else of the tar is read, and no path
    /// of it is a path that is written to.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLayout`] for a tar with no `oci-layout` of the
    /// version 1.0.0 or no `index.json`, [`Error::DigestMismatch`] for a
    /// blob that is not what its name says, [`Error::MissingContent`]
    /// where `index.json` lists what the tar does not have, and
    /// [`Error::InvalidLayer`] for what is not a tar.
    pub fn load(from: &mut dyn Read, dir: impl Into<std::path::PathBuf>) -> Result<Layout> {
        let layout = Layout::create(dir)?;
        let bad = |why: &str| Error::InvalidLayout("the tar".to_string(), why.to_string());
        let mut reader = tar::Reader::new(from, "the tar of a layout");
        let (mut marker, mut index): (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
        while let Some(entry) = reader.next()? {
            if !entry.is_file() {
                continue;
            }
            let name = String::from_utf8_lossy(entry.name()).into_owned();
            if name == "oci-layout" || name == "index.json" {
                if entry.size > MANIFEST_MAX {
                    return Err(crate::error::too_large(
                        format!("{name} of the tar"),
                        MANIFEST_MAX,
                    ));
                }
                let mut bytes = Vec::new();
                reader.data(&mut bytes)?;
                match name.as_str() {
                    "oci-layout" => marker = Some(bytes),
                    _ => index = Some(bytes),
                }
            } else if let Some(hex) = name.strip_prefix("blobs/sha256/") {
                // a name that is not a digest's is no blob's
                let Ok(digest) = Digest::new(&format!("sha256:{hex}")) else {
                    continue;
                };
                let mut staged = layout.stage(entry.size)?;
                reader.data(&mut staged)?;
                staged.keep(&format!("{name} of the tar"), &digest, Some(entry.size))?;
            }
        }
        let marker: Value =
            serde_json::from_slice(&marker.ok_or_else(|| bad("it has no oci-layout"))?)
                .map_err(|error| bad(&format!("oci-layout: {error}")))?;
        if marker["imageLayoutVersion"] != "1.0.0" {
            return Err(bad("its version is not 1.0.0"));
        }
        let index = index.ok_or_else(|| bad("it has no index.json"))?;
        let listed: Vec<crate::Descriptor> = match serde_json::from_slice::<Value>(&index) {
            Ok(Value::Object(index)) if index.get("schemaVersion") == Some(&json!(2)) => {
                let entries = index.get("manifests").cloned().unwrap_or_else(|| json!([]));
                serde_json::from_value(entries)
                    .map_err(|error| bad(&format!("index.json: {error}")))?
            }
            _ => return Err(bad("its index.json is not an index")),
        };
        for mut entry in listed {
            if layout.size(&entry.digest)?.is_none() {
                let within = "the tar".to_string();
                return Err(Error::MissingContent(entry.digest.to_string(), within));
            }
            match entry.annotations.remove(REF_NAME) {
                Some(name) => layout.set_ref(&name, &entry)?,
                None => layout.add_referrer(&entry)?,
            }
        }
        Ok(layout)
    }
}
