//! A registry in an S3 bucket.
//!
//! The test that reaches S3 is run with a place it may write to, and
//! credentials that may read, write, delete and list there:
//!
//!     OOCI_S3_TEST=s3://bucket/path cargo test --features s3 --test s3 -- --ignored
//!
//! It uses a path of its own under the one that was given, and deletes what
//! it wrote. What S3 has for an object's `Cache-Control` is asked of the
//! `aws` command, since a store does not say it back.

#![cfg(feature = "s3")]

mod common;

use common::{k, multi, same_blobs};
use ooci::ostore::{
    self, Got, Meta, Object, ObjectKey, Prefix, Size, Source, Store, Tag, When, Wrote,
};
use ooci::{Layout, Local, Platforms, Reference, Registry, media_type};
use std::{
    io::Write,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::SystemTime,
};

/// A store that says which keys were written.
struct Counted {
    inner: Box<dyn Store>,
    writes: Arc<Mutex<Vec<String>>>,
}

impl Source for Counted {
    fn read(&self, key: &ObjectKey, to: &mut dyn Write) -> ostore::Result<bool> {
        self.inner.read(key, to)
    }

    fn read_from(&self, key: &ObjectKey, offset: u64, to: &mut dyn Write) -> ostore::Result<bool> {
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

impl Store for Counted {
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
        self.writes.lock().unwrap().push(key.to_string());
        self.inner.write_if(key, from, when, meta)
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

/// Deletes what is in a store when it is dropped, whether the test passed
/// or not.
struct Emptied(Box<dyn Store>);

impl Drop for Emptied {
    fn drop(&mut self) {
        for object in self.0.list(&Prefix::all()).unwrap_or_default() {
            let _ = self.0.delete(&object.key);
        }
    }
}

/// What S3 has for the `Cache-Control` and the `Content-Type` of the object
/// at `url`, which is `s3://bucket/key`.
fn said_of(url: &str) -> (String, String) {
    let (bucket, key) = url.strip_prefix("s3://").unwrap().split_once('/').unwrap();
    let output = Command::new("aws")
        .args(["s3api", "head-object", "--bucket", bucket, "--key", key])
        .args(["--query", "[CacheControl,ContentType]", "--output", "json"])
        .output()
        .expect("the aws command is run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let said: (Option<String>, Option<String>) = serde_json::from_slice(&output.stdout).unwrap();
    (said.0.unwrap_or_default(), said.1.unwrap_or_default())
}

#[test]
#[ignore = "reaches S3"]
fn an_index_is_published_to_a_bucket_and_pulled_from_it() {
    let given = std::env::var("OOCI_S3_TEST").expect("OOCI_S3_TEST names a bucket");
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let url = format!("{}/tests/live-{at}", given.trim_end_matches('/'));
    let store = Emptied(ostore::open(&url).unwrap());
    let list = || store.0.list(&Prefix::all()).unwrap();
    assert!(list().is_empty());

    let writes = Arc::new(Mutex::new(Vec::new()));
    let registry = Registry::new(Box::new(Counted {
        inner: ostore::open(&url).unwrap(),
        writes: writes.clone(),
    }));
    let (made, index, [arm, amd]) = multi();
    let reference: Reference = "acme.com/tools/app:2.0".parse().unwrap();
    let published = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(published, index);
    // ten of the image, and what answers /v2/
    assert_eq!(writes.lock().unwrap().len(), 11);
    assert_eq!(writes.lock().unwrap()[8], "v2/");
    assert!(registry.has_ping().unwrap());

    // the keys, and what S3 says of each: its media type and how long it
    // may be kept
    let immutable = "public, max-age=31536000, immutable";
    let listed = list();
    let found: Vec<(String, String, String)> = listed
        .iter()
        .map(|object| {
            let (kept, kind) = said_of(&format!("{url}/{}", object.key));
            // the store says the same media type
            assert_eq!(
                store.0.media_type(&object.key).unwrap().as_deref(),
                Some(kind.as_str())
            );
            (object.key.to_string(), kind, kept)
        })
        .collect();
    let app = "v2/acme.com/tools/app";
    let mut expected = vec![
        (
            format!("{app}/manifests/2.0"),
            media_type::OCI_INDEX,
            "no-cache",
        ),
        (
            format!("{app}/manifests/{}", index.digest),
            media_type::OCI_INDEX,
            immutable,
        ),
        (
            format!("{app}/manifests/{}", arm.digest),
            media_type::OCI_MANIFEST,
            immutable,
        ),
        (
            format!("{app}/manifests/{}", amd.digest),
            media_type::OCI_MANIFEST,
            immutable,
        ),
        (format!("{app}/tags/list"), "application/json", "no-cache"),
        // what answers /v2/, under the root of the store as the rest is
        ("v2/".to_string(), "application/json", "no-cache"),
    ];
    for image in [&arm, &amd] {
        let document = made.layout.document(&image.digest).unwrap();
        let manifest = document.as_manifest().unwrap();
        for blob in std::iter::once(&manifest.config).chain(&manifest.layers) {
            let key = format!("{app}/blobs/{}", blob.digest);
            expected.push((key, "application/octet-stream", immutable));
        }
    }
    expected.sort();
    expected.dedup();
    assert_eq!(expected.len(), 11);
    let mut ping = Vec::new();
    assert!(store.0.read(&k("v2/"), &mut ping).unwrap());
    assert_eq!(ping, b"{}");
    let expected: Vec<(String, String, String)> = expected
        .into_iter()
        .map(|(key, kind, kept)| (key, kind.to_string(), kept.to_string()))
        .collect();
    assert_eq!(found, expected);

    // pulled from the bucket, it is what was published
    let reading = Registry::open_source(&url).unwrap();
    let pulled = Layout::create(made.dir.path().join("pulled")).unwrap();
    let got = reading.pull(&reference, &Platforms::All, &pulled).unwrap();
    assert_eq!(got, index);
    same_blobs(&made.layout, &pulled);
    let tags = reading.tags(reference.name()).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].as_str(), "2.0");
    let mut tagged = Vec::new();
    assert!(
        store
            .0
            .read(&k(&format!("{app}/tags/list")), &mut tagged)
            .unwrap()
    );
    assert_eq!(tagged, br#"{"name":"acme.com/tools/app","tags":["2.0"]}"#);

    // published again, nothing is sent: no write was asked for, and S3 has
    // each object as it was last written the first time
    writes.lock().unwrap().clear();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(*writes.lock().unwrap(), Vec::<String>::new());
    assert_eq!(list(), listed);

    // nor by another registry over the same root: what answers /v2/ is
    // there, and is not written again
    let writes = Arc::new(Mutex::new(Vec::new()));
    let another = Registry::new(Box::new(Counted {
        inner: ostore::open(&url).unwrap(),
        writes: writes.clone(),
    }));
    assert!(another.has_ping().unwrap());
    another
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(*writes.lock().unwrap(), Vec::<String>::new());
    assert_eq!(list(), listed);
    drop(another);

    // what the test wrote is deleted
    drop(registry);
    let url = url.clone();
    drop(store);
    assert!(
        ostore::open(&url)
            .unwrap()
            .list(&Prefix::all())
            .unwrap()
            .is_empty()
    );
}
