//! What the tests share: images that are made here, of small made-up
//! layers, and a store that says what was asked of it.

#![allow(dead_code)]

use ooci::ostore::{
    self, Got, MemoryStore, Meta, Object, ObjectKey, Prefix, Size, Source, Store, Tag, When, Wrote,
};
use ooci::{Descriptor, Digest, Layout, Platform, media_type};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

/// A key of a store.
pub fn k(text: &str) -> ObjectKey {
    text.parse().unwrap()
}

/// Bytes that stand for a layer: `len` of them, made from `seed`.
pub fn layer(seed: &str, len: usize) -> Vec<u8> {
    seed.bytes().cycle().take(len).collect()
}

/// Add `bytes` to `layout` as a blob, and give what names it.
pub fn blob(layout: &Layout, kind: &str, bytes: &[u8]) -> Descriptor {
    let digest = Digest::of(bytes);
    let size = layout.add_blob(&digest, &mut &bytes[..]).unwrap();
    assert_eq!(size, bytes.len() as u64);
    Descriptor::new(kind, digest, size)
}

/// Add an image for one platform to `layout`: a configuration, the layers
/// `layers`, and a manifest of them. Gives what names the manifest.
pub fn image(layout: &Layout, platform: &Platform, layers: &[Vec<u8>]) -> Descriptor {
    let config = json!({
        "architecture": platform.architecture,
        "os": platform.os,
        "rootfs": { "type": "layers", "diff_ids": [] },
    });
    let config = blob(
        layout,
        "application/vnd.oci.image.config.v1+json",
        &serde_json::to_vec(&config).unwrap(),
    );
    let layers: Vec<Descriptor> = layers
        .iter()
        .map(|bytes| blob(layout, "application/vnd.oci.image.layer.v1.tar", bytes))
        .collect();
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_MANIFEST,
        "config": config,
        "layers": layers,
    });
    layout
        .add_manifest(&serde_json::to_vec_pretty(&manifest).unwrap())
        .unwrap()
}

/// Add an index of `images`, each for its platform, to `layout`. Gives what
/// names the index.
pub fn index(layout: &Layout, images: &[(Descriptor, Platform)]) -> Descriptor {
    let manifests: Vec<Descriptor> = images
        .iter()
        .map(|(image, platform)| {
            let mut entry = image.clone();
            entry.platform = Some(platform.clone());
            entry
        })
        .collect();
    let index = json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_INDEX,
        "manifests": manifests,
        "annotations": { "org.example.made-by": "the tests" },
    });
    layout
        .add_manifest(&serde_json::to_vec_pretty(&index).unwrap())
        .unwrap()
}

pub fn arm64() -> Platform {
    Platform::new("linux", "arm64")
}

pub fn amd64() -> Platform {
    Platform::new("linux", "amd64")
}

/// A layout in a directory of its own, which is removed with it.
pub struct Made {
    pub dir: tempfile::TempDir,
    pub layout: Layout,
}

pub fn empty() -> Made {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::create(dir.path().join("layout")).unwrap();
    Made { dir, layout }
}

/// A layout with an image for one platform in it, named `app`: a
/// configuration and two layers.
pub fn single() -> (Made, Descriptor) {
    let made = empty();
    let layers = [layer("first layer ", 4000), layer("second layer ", 70_000)];
    let image = image(&made.layout, &arm64(), &layers);
    made.layout.set_ref("app", &image).unwrap();
    (made, image)
}

/// A layout with an index of two platforms in it, named `app`. The two
/// images have a layer in common. Gives what names the index, and the two
/// manifests: arm64's and amd64's.
pub fn multi() -> (Made, Descriptor, [Descriptor; 2]) {
    let made = empty();
    let shared = layer("a layer both have ", 9000);
    let arm = image(
        &made.layout,
        &arm64(),
        &[shared.clone(), layer("arm64 ", 5000)],
    );
    let amd = image(&made.layout, &amd64(), &[shared, layer("amd64 ", 6000)]);
    let index = index(
        &made.layout,
        &[(arm.clone(), arm64()), (amd.clone(), amd64())],
    );
    made.layout.set_ref("app", &index).unwrap();
    (made, index, [arm, amd])
}

/// The names of the files in the directory of a layout's blobs, in order.
pub fn blobs(layout: &Layout) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(layout.root().join("blobs/sha256"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// That two layouts hold the same blobs, byte for byte.
pub fn same_blobs(a: &Layout, b: &Layout) {
    assert_eq!(blobs(a), blobs(b));
    for name in blobs(a) {
        let path = |layout: &Layout| layout.root().join("blobs/sha256").join(&name);
        assert_eq!(
            std::fs::read(path(a)).unwrap(),
            std::fs::read(path(b)).unwrap(),
            "{name}"
        );
    }
}

/// What is done before a write on a condition is passed on: it is given the
/// store, and the key that is about to be written.
pub type Before = Box<dyn FnMut(&MemoryStore, &ObjectKey) + Send>;

/// A store in memory that says what was asked of it, and that can be made
/// to behave as a store does when another writes to it, or when a read
/// stops part of the way.
#[derive(Default)]
pub struct Watched {
    pub inner: MemoryStore,
    /// The key of each write, in order.
    pub writes: Mutex<Vec<String>>,
    /// The key of each read, in order, and of each read from an offset as
    /// `key@offset`.
    pub reads: Mutex<Vec<String>>,
    /// What is done before each write on a condition.
    pub before: Mutex<Option<Before>>,
    /// The key of an object whose next read stops half way.
    pub cut: Mutex<Option<String>>,
    /// The key of an object that is sent with more after it than it has:
    /// 64 KiB at a time, a thousand times, or until no more is taken.
    pub flood: Mutex<Option<String>>,
    /// How many times more was offered after the end of that object.
    pub flooded: Mutex<u32>,
}

impl Watched {
    pub fn new() -> Arc<Watched> {
        Arc::new(Watched::default())
    }

    pub fn written(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }

    pub fn read_keys(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }

    /// Forget what was asked.
    pub fn forget(&self) {
        self.writes.lock().unwrap().clear();
        self.reads.lock().unwrap().clear();
    }
}

impl Source for Watched {
    fn read(&self, key: &ObjectKey, to: &mut dyn Write) -> ostore::Result<bool> {
        self.reads.lock().unwrap().push(key.to_string());
        let cut = self.cut.lock().unwrap().take_if(|cut| *cut == key.as_str());
        if cut.is_some() {
            let mut all = Vec::new();
            self.inner.read(key, &mut all)?;
            to.write_all(&all[..all.len() / 2])?;
            return Err(std::io::Error::other("the connection was reset").into());
        }
        if self.flood.lock().unwrap().as_deref() == Some(key.as_str()) {
            self.inner.read(key, to)?;
            for _ in 0..1000 {
                *self.flooded.lock().unwrap() += 1;
                to.write_all(&[0; 64 * 1024])?;
            }
            return Ok(true);
        }
        self.inner.read(key, to)
    }

    fn read_from(&self, key: &ObjectKey, offset: u64, to: &mut dyn Write) -> ostore::Result<bool> {
        self.reads.lock().unwrap().push(format!("{key}@{offset}"));
        self.inner.read_from(key, offset, to)
    }

    fn read_versioned(
        &self,
        key: &ObjectKey,
        known: Option<&Tag>,
        to: &mut dyn Write,
    ) -> ostore::Result<Got> {
        self.inner.read_versioned(key, known, to)
    }

    fn size(&self, key: &ObjectKey) -> ostore::Result<Size> {
        self.inner.size(key)
    }

    fn media_type(&self, key: &ObjectKey) -> ostore::Result<Option<String>> {
        self.inner.media_type(key)
    }
}

impl Store for Watched {
    fn write(&self, key: &ObjectKey, from: &Path, meta: &Meta) -> ostore::Result<()> {
        self.writes.lock().unwrap().push(key.to_string());
        self.inner.write(key, from, meta)
    }

    fn write_if(
        &self,
        key: &ObjectKey,
        from: &Path,
        when: &When,
        meta: &Meta,
    ) -> ostore::Result<Wrote> {
        if let Some(before) = self.before.lock().unwrap().as_mut() {
            before(&self.inner, key);
        }
        let wrote = self.inner.write_if(key, from, when, meta)?;
        if wrote == Wrote::Written {
            self.writes.lock().unwrap().push(key.to_string());
        }
        Ok(wrote)
    }

    fn copy(&self, from: &ObjectKey, to: &ObjectKey) -> ostore::Result<bool> {
        self.inner.copy(from, to)
    }

    fn delete(&self, key: &ObjectKey) -> ostore::Result<()> {
        self.inner.delete(key)
    }

    fn list(&self, prefix: &Prefix) -> ostore::Result<Vec<Object>> {
        self.inner.list(prefix)
    }
}

/// Put `bytes` under `key` of `store`, with nothing said of them.
pub fn put(store: &dyn Store, key: &str, bytes: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("object");
    std::fs::write(&file, bytes).unwrap();
    store.write(&k(key), &file, &Meta::none()).unwrap();
}

/// The object under `key` of `store`.
pub fn get(store: &dyn Source, key: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    assert!(store.read(&k(key), &mut bytes).unwrap(), "{key}");
    bytes
}

/// The keys of every object of `store`, in order.
pub fn keys(store: &dyn Store) -> Vec<String> {
    let all = store.list(&Prefix::all()).unwrap();
    all.into_iter()
        .map(|object| object.key.to_string())
        .collect()
}
