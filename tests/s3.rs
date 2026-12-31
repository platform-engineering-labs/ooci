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

use common::signing::{NOW, Pki, SIGNED};
use common::{k, multi, same_blobs};
use ooci::opki::Algorithm;
use ooci::ostore::{
    self, Got, Meta, Object, ObjectKey, Prefix, Size, Source, Store, Tag, When, Wrote,
};
use ooci::{
    Entry, ImageBuilder, ImageConfig, LayerOptions, Layout, Local, Platform, Platforms,
    PublishOptions, PullOptions, Reference, Registry, Trust, media_type,
};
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
    /// The key each copy was made to.
    copies: Arc<Mutex<Vec<String>>>,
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

    fn metadata(
        &self,
        key: &ObjectKey,
    ) -> ostore::Result<Option<std::collections::BTreeMap<String, String>>> {
        self.inner.metadata(key)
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
        let copied = self.inner.copy(from, to)?;
        if copied {
            self.copies.lock().unwrap().push(to.to_string());
        }
        Ok(copied)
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

/// What S3 has as the metadata `docker-content-digest` of the object at
/// `url`, which is what it answers as `x-amz-meta-docker-content-digest`.
fn digest_said(url: &str) -> Option<String> {
    let (bucket, key) = url.strip_prefix("s3://").unwrap().split_once('/').unwrap();
    let output = Command::new("aws")
        .args(["s3api", "head-object", "--bucket", bucket, "--key", key])
        .args(["--query", "Metadata", "--output", "json"])
        .output()
        .expect("the aws command is run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // of an object with no metadata the command says nothing at all
    if output.stdout.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let said: Option<std::collections::BTreeMap<String, String>> =
        serde_json::from_slice(&output.stdout).unwrap();
    said.unwrap_or_default().remove("docker-content-digest")
}

/// Every object of a store.
fn list_all(store: &Emptied) -> Vec<Object> {
    store.0.list(&Prefix::all()).unwrap()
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
        copies: Arc::default(),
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
    // a manifest, under its tag and under its digest, has its digest beside
    // it as S3 keeps it, and the store says the same; a blob has none
    for (key, digest) in [
        (format!("{app}/manifests/2.0"), &index.digest),
        (format!("{app}/manifests/{}", index.digest), &index.digest),
        (format!("{app}/manifests/{}", arm.digest), &arm.digest),
    ] {
        let said = digest_said(&format!("{url}/{key}"));
        assert_eq!(said, Some(digest.to_string()), "{key}");
        let said = store.0.metadata(&k(&key)).unwrap().unwrap();
        assert_eq!(
            said.get("docker-content-digest"),
            Some(&digest.to_string()),
            "{key}"
        );
    }
    for object in &listed {
        if !object.key.contains("/manifests/") {
            let said = digest_said(&format!("{url}/{}", object.key));
            assert_eq!(said, None, "{}", object.key);
        }
    }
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
        copies: Arc::default(),
    }));
    assert!(another.has_ping().unwrap());
    another
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(*writes.lock().unwrap(), Vec::<String>::new());
    assert_eq!(list(), listed);
    drop(another);

    // signed, the signature is beside the image as what refers to it: the
    // list, and the same list under the tag clients fall back to, each an
    // index that may change
    let pki = Pki::new("acme.com", Algorithm::EcdsaP256);
    let signature = registry.sign(&reference, &pki.signer(), SIGNED).unwrap();
    let name = reference.name();
    let list = ooci::referrers_key(name, &index.digest);
    let tag = ooci::referrers_tag_key(name, &index.digest);
    assert_eq!(list, format!("{app}/referrers/{}", index.digest));
    assert_eq!(
        tag,
        format!("{app}/manifests/sha256-{}", index.digest.hex())
    );
    let read = |key: &str| {
        let mut bytes = Vec::new();
        assert!(store.0.read(&k(key), &mut bytes).unwrap(), "{key}");
        bytes
    };
    for key in [&list, &tag] {
        let said = said_of(&format!("{url}/{key}"));
        assert_eq!(
            said,
            ("no-cache".to_string(), media_type::OCI_INDEX.to_string())
        );
    }
    assert_eq!(read(&list), read(&tag));
    // the list and the tag each say the digest of their bytes, and the
    // signature's manifest its own
    let of_list = ooci::Digest::of(&read(&list)).to_string();
    for key in [&list, &tag] {
        let said = digest_said(&format!("{url}/{key}"));
        assert_eq!(said, Some(of_list.clone()), "{key}");
    }
    let of_signature = format!("{url}/{app}/manifests/{}", signature.digest);
    assert_eq!(
        digest_said(&of_signature),
        Some(signature.digest.to_string())
    );
    let listed: serde_json::Value = serde_json::from_slice(&read(&list)).unwrap();
    assert_eq!(listed["manifests"], serde_json::json!([signature]));
    let by_digest = format!("{app}/manifests/{}", signature.digest);
    let said = said_of(&format!("{url}/{by_digest}"));
    assert_eq!(
        said,
        (immutable.to_string(), media_type::OCI_MANIFEST.to_string())
    );
    // the envelope, the empty configuration, the manifest, the list and
    // the tag
    assert_eq!(list_all(&store).len(), 11 + 5);

    // verified through another registry, opened to be read, and pulled with
    // the signature into a layout that is verified with no store
    let trust = Trust::snapshot(pki.trust(NOW));
    let reading = Registry::open_source(&url).unwrap();
    let verified = reading.verify(&reference, &trust, NOW).unwrap();
    assert_eq!(verified.descriptor, index);
    assert_eq!(verified.signatures.len(), 1);
    assert_eq!(verified.signatures[0].digest, signature.digest);
    assert_eq!(verified.signatures[0].by.name(), "images");
    let mut options = PullOptions::default();
    options.referrers = true;
    options.expect = Some(verified.descriptor.digest.clone());
    let signed = Layout::create(made.dir.path().join("signed")).unwrap();
    reading.pull_with(&reference, &signed, &options).unwrap();
    let on_disk = signed
        .verify_image(Local::Digest(&index.digest), name, &trust, NOW)
        .unwrap();
    assert_eq!(on_disk.signatures[0].digest, signature.digest);
    // signed again, there are two
    registry.sign(&reference, &pki.signer(), SIGNED).unwrap();
    assert_eq!(
        reading
            .verify(&reference, &trust, NOW)
            .unwrap()
            .signatures
            .len(),
        2
    );
    assert_eq!(read(&list), read(&tag));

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

/// An image that is built here, of small made-up files, for `platform`.
fn built(layout: &Layout, platform: &Platform) -> ooci::Descriptor {
    let layer = |path: &str, contents: &[u8]| {
        let entries = vec![Entry::file(path, 0o755, contents.len() as u64, contents)];
        layout.add_layer(entries, &LayerOptions::default()).unwrap()
    };
    let mut config = ImageConfig::default();
    config.entrypoint = Some(vec!["/usr/bin/app".to_string()]);
    ImageBuilder::new(platform.clone())
        .layer(layer("usr/share/app/data", &[7; 5000]))
        .layer(layer("usr/bin/app", platform.to_string().as_bytes()))
        .config(config)
        .build(layout)
        .unwrap()
}

#[test]
#[ignore = "reaches S3"]
fn platforms_are_added_to_a_tag_in_a_bucket_and_blobs_are_copied_there() {
    let given = std::env::var("OOCI_S3_TEST").expect("OOCI_S3_TEST names a bucket");
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let url = format!("{}/tests/built-{at}", given.trim_end_matches('/'));
    let store = Emptied(ostore::open(&url).unwrap());
    let (writes, copies) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let registry = Registry::new(Box::new(Counted {
        inner: ostore::open(&url).unwrap(),
        writes: writes.clone(),
        copies: copies.clone(),
    }));

    // two platforms of one image, each built as its own runner would
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::create(dir.path().join("layout")).unwrap();
    let (arm, amd) = (
        built(&layout, &Platform::new("linux", "arm64")),
        built(&layout, &Platform::new("linux", "amd64")),
    );
    let reference: Reference = "acme.com/tools/app:1.0".parse().unwrap();
    let app = "v2/acme.com/tools/app";

    // one is published plainly, and the other is added to the tag
    registry
        .publish(&layout, Local::Digest(&arm.digest), &reference)
        .unwrap();
    let index = registry
        .add_platform(&layout, Local::Digest(&amd.digest), &reference)
        .unwrap();
    assert_eq!(index.media_type, media_type::OCI_INDEX);
    let mut tagged = Vec::new();
    assert!(
        store
            .0
            .read(&k(&format!("{app}/manifests/1.0")), &mut tagged)
            .unwrap()
    );
    let read: serde_json::Value = serde_json::from_slice(&tagged).unwrap();
    assert_eq!(read["mediaType"], media_type::OCI_INDEX);
    // in the order of their platforms
    assert_eq!(read["manifests"], serde_json::json!([amd, arm]));
    let said = said_of(&format!("{url}/{app}/manifests/1.0"));
    assert_eq!(
        said,
        ("no-cache".to_string(), media_type::OCI_INDEX.to_string())
    );
    // it is also under its digest, as what never changes
    let by_digest = format!("{app}/manifests/{}", index.digest);
    let mut same = Vec::new();
    assert!(store.0.read(&k(&by_digest), &mut same).unwrap());
    assert_eq!(same, tagged);
    let immutable = "public, max-age=31536000, immutable";
    let said = said_of(&format!("{url}/{by_digest}"));
    assert_eq!(
        said,
        (immutable.to_string(), media_type::OCI_INDEX.to_string())
    );
    // the tag that a platform was added to, and the index under its
    // digest, say that digest
    for key in [format!("{app}/manifests/1.0"), by_digest.clone()] {
        let said = digest_said(&format!("{url}/{key}"));
        assert_eq!(said, Some(index.digest.to_string()), "{key}");
    }
    // added again, nothing is written
    writes.lock().unwrap().clear();
    let again = registry
        .add_platform(&layout, Local::Digest(&amd.digest), &reference)
        .unwrap();
    assert_eq!(again, index);
    assert_eq!(*writes.lock().unwrap(), Vec::<String>::new());

    // pulled, it is both images as they were built
    let reading = Registry::open_source(&url).unwrap();
    let pulled = Layout::create(dir.path().join("pulled")).unwrap();
    let got = reading.pull(&reference, &Platforms::All, &pulled).unwrap();
    assert_eq!(got, index);
    for image in [&arm, &amd] {
        let (theirs, ours) = (
            pulled.document(&image.digest).unwrap(),
            layout.document(&image.digest).unwrap(),
        );
        assert_eq!(theirs.bytes(), ours.bytes());
        for blob in &ours.as_manifest().unwrap().layers {
            assert_eq!(pulled.verify(&blob.digest).unwrap(), blob.size);
        }
    }

    // under a second name, with the first to look in: every blob is copied
    // by S3, and none is sent
    writes.lock().unwrap().clear();
    let mut options = PublishOptions::default();
    options.copy_from = vec![reference.name().clone()];
    let other: Reference = "acme.com/tools/other:1.0".parse().unwrap();
    registry
        .publish_with(&layout, Local::Digest(&arm.digest), &other, &options)
        .unwrap();
    let sent = writes.lock().unwrap().clone();
    assert_eq!(
        sent.iter().filter(|key| key.contains("/blobs/")).count(),
        0,
        "{sent:?}"
    );
    // a configuration and two layers
    assert_eq!(copies.lock().unwrap().len(), 3);
    for key in copies.lock().unwrap().iter() {
        assert!(
            key.starts_with("v2/acme.com/tools/other/blobs/sha256:"),
            "{key}"
        );
        let said = said_of(&format!("{url}/{key}"));
        assert_eq!(
            said,
            (
                immutable.to_string(),
                "application/octet-stream".to_string()
            )
        );
        // a blob that S3 copied says no digest, as one that was sent
        assert_eq!(digest_said(&format!("{url}/{key}")), None, "{key}");
    }
    let copied = Layout::create(dir.path().join("copied")).unwrap();
    assert_eq!(
        reading
            .pull(&other, &Platforms::All, &copied)
            .unwrap()
            .digest,
        arm.digest
    );

    // what the test wrote is deleted
    drop(registry);
    drop(store);
    assert!(
        ostore::open(&url)
            .unwrap()
            .list(&Prefix::all())
            .unwrap()
            .is_empty()
    );
}
