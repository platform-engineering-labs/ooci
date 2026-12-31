//! Publishing to a store and pulling from one: a store in memory and one in
//! a directory.

mod common;

use common::{Watched, amd64, arm64, blobs, get, k, keys, multi, put, same_blobs, single};
use ooci::ostore::{FsStore, MemoryStore, Source, Store};
use ooci::{
    CACHE_IMMUTABLE, CACHE_MUTABLE, Descriptor, Digest, Layout, Limits, Local, Platform, Platforms,
    Pointer, Reference, Registry, TAG_LIST_TRIES, blob_key, manifest_key, media_type, tags_key,
};
use std::sync::Arc;

fn r(text: &str) -> Reference {
    text.parse().unwrap()
}

const APP: &str = "acme.com/tools/app";

/// A layout with nothing in it, in a directory under `dir`.
fn fresh(dir: &tempfile::TempDir, name: &str) -> Layout {
    Layout::create(dir.path().join(name)).unwrap()
}

/// The key of a manifest or an index of the image, by its digest.
fn by_digest(what: &Descriptor) -> String {
    manifest_key(r(APP).name(), &Pointer::Digest(what.digest.clone()))
}

/// The key of a blob of the image.
fn blob_of(digest: &Digest) -> String {
    blob_key(r(APP).name(), digest)
}

/// The layers and the configuration that the manifest `what` of `layout`
/// names.
fn parts(layout: &Layout, what: &Descriptor) -> Vec<Descriptor> {
    let document = layout.document(&what.digest).unwrap();
    let manifest = document.as_manifest().unwrap();
    let mut parts = vec![manifest.config.clone()];
    parts.extend(manifest.layers.iter().cloned());
    parts
}

#[test]
fn an_image_for_one_platform_is_published_and_pulled_as_it_was() {
    let (made, image) = single();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:1.2.0");

    let published = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(published, image);
    assert_eq!(published.media_type, media_type::OCI_MANIFEST);

    // by its tag and by its digest it is the bytes that were in the layout
    let bytes = std::fs::read(made.layout.blob_path(&image.digest)).unwrap();
    let (found, resolved) = registry.resolve(&reference).unwrap();
    assert_eq!((&found, &resolved), (&image, &bytes));
    let pinned = r(&format!("{APP}@{}", image.digest));
    assert_eq!(registry.resolve(&pinned).unwrap(), (image.clone(), bytes));

    let pulled = fresh(&made.dir, "pulled");
    let got = registry.pull(&reference, &Platforms::All, &pulled).unwrap();
    assert_eq!(got, image);
    same_blobs(&made.layout, &pulled);
    // the name in the layout is the reference
    let named = pulled.find("acme.com/tools/app:1.2.0").unwrap().unwrap();
    assert_eq!(named.digest, image.digest);
    assert_eq!(named.size, image.size);
    assert_eq!(named.media_type, image.media_type);

    // a name alone is the tag latest, and is written so in the layout
    registry
        .publish(&made.layout, Local::Digest(&image.digest), &r(APP))
        .unwrap();
    registry.pull(&r(APP), &Platforms::All, &pulled).unwrap();
    assert!(pulled.find("acme.com/tools/app:latest").unwrap().is_some());
    let tags = registry.tags(reference.name()).unwrap();
    let tags: Vec<&str> = tags.iter().map(|tag| tag.as_str()).collect();
    assert_eq!(tags, ["1.2.0", "latest"]);
}

#[test]
fn an_index_of_platforms_is_published_and_pulled_as_it_was_in_a_directory() {
    let (made, index, _) = multi();
    let store = FsStore::new(made.dir.path().join("store"));
    let registry = Registry::new(Box::new(store));
    let reference = r("acme.com/tools/app:2.0");

    let published = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(published, index);
    assert_eq!(published.media_type, media_type::OCI_INDEX);

    // the same store, opened by its path to be read
    let url = made.dir.path().join("store").display().to_string();
    let reading = Registry::open_source(&url).unwrap();
    let pulled = fresh(&made.dir, "pulled");
    let got = reading.pull(&reference, &Platforms::All, &pulled).unwrap();
    assert_eq!(got, index);
    same_blobs(&made.layout, &pulled);
    // an index, two manifests, two configurations and three layers: one
    // layer is in both images
    assert_eq!(blobs(&pulled).len(), 8);

    // what was opened to be read is not written
    let error = reading
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "read-only");
}

#[test]
fn only_the_platforms_that_are_asked_for_are_pulled() {
    let (made, index, [arm, amd]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    let pulled = fresh(&made.dir, "pulled");
    let only = Platforms::Only(vec![arm64()]);
    let got = registry.pull(&reference, &only, &pulled).unwrap();
    // the index is kept whole, as the bytes it is
    assert_eq!(got, index);
    let mut wanted = vec![index.digest.clone(), arm.digest.clone()];
    wanted.extend(
        parts(&made.layout, &arm)
            .into_iter()
            .map(|part| part.digest),
    );
    let mut wanted: Vec<&str> = wanted.iter().map(Digest::hex).collect();
    wanted.sort_unstable();
    assert_eq!(blobs(&pulled), wanted);
    assert_eq!(pulled.size(&amd.digest).unwrap(), None);

    // a variant that is asked for is the variant that is taken
    let v8 = "linux/arm64/v9".parse::<Platform>().unwrap();
    for none in [vec![v8], vec![Platform::new("linux", "riscv64")], vec![]] {
        let other = fresh(&made.dir, "other");
        let error = registry
            .pull(&reference, &Platforms::Only(none), &other)
            .unwrap_err();
        assert_eq!(error.code(), "no-matching-platform");
        assert!(blobs(&other).is_empty());
        assert!(other.index().unwrap().is_empty());
        std::fs::remove_dir_all(other.root()).unwrap();
    }

    // both that are asked for are both
    let both = fresh(&made.dir, "both");
    let only = Platforms::Only(vec![amd64(), arm64()]);
    registry.pull(&reference, &only, &both).unwrap();
    same_blobs(&made.layout, &both);
}

#[test]
fn every_object_has_its_key_its_media_type_and_its_cache_control() {
    let (made, index, [arm, amd]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    registry
        .publish(
            &made.layout,
            Local::Named("app"),
            &r("acme.com/tools/app:2.0"),
        )
        .unwrap();

    let layers = "application/octet-stream";
    let mut expected: Vec<(String, &str, &str)> = vec![
        (
            "v2/acme.com/tools/app/manifests/2.0".to_string(),
            media_type::OCI_INDEX,
            "no-cache",
        ),
        (
            format!("v2/acme.com/tools/app/manifests/{}", index.digest),
            media_type::OCI_INDEX,
            "public, max-age=31536000, immutable",
        ),
        (
            "v2/acme.com/tools/app/tags/list".to_string(),
            "application/json",
            "no-cache",
        ),
        // what answers /v2/
        ("v2/".to_string(), "application/json", "no-cache"),
    ];
    for image in [&arm, &amd] {
        expected.push((
            format!("v2/acme.com/tools/app/manifests/{}", image.digest),
            media_type::OCI_MANIFEST,
            "public, max-age=31536000, immutable",
        ));
        for part in parts(&made.layout, image) {
            expected.push((
                format!("v2/acme.com/tools/app/blobs/{}", part.digest),
                layers,
                "public, max-age=31536000, immutable",
            ));
        }
    }
    expected.sort();
    expected.dedup();
    // what answers /v2/, 3 that change or name the index, 2 manifests, 2
    // configurations and 3 layers
    assert_eq!(expected.len(), 11);

    let found: Vec<(String, String, String)> = keys(&store)
        .into_iter()
        .map(|key| {
            let kind = store.media_type(&k(&key)).unwrap().unwrap();
            let kept = store.cache_control(&k(&key)).unwrap();
            (key, kind, kept)
        })
        .collect();
    let expected: Vec<(String, String, String)> = expected
        .into_iter()
        .map(|(key, kind, kept)| (key, kind.to_string(), kept.to_string()))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(CACHE_IMMUTABLE, "public, max-age=31536000, immutable");
    assert_eq!(CACHE_MUTABLE, "no-cache");

    assert_eq!(get(&store, "v2/"), b"{}");
    assert!(registry.has_ping().unwrap());

    // a manifest under its digest and under its tag is the same bytes, and
    // the list of tags is the JSON a registry gives
    let tagged = get(&store, "v2/acme.com/tools/app/manifests/2.0");
    assert_eq!(tagged, get(&store, &by_digest(&index)));
    assert_eq!(
        get(&store, "v2/acme.com/tools/app/tags/list"),
        br#"{"name":"acme.com/tools/app","tags":["2.0"]}"#
    );
}

#[test]
fn publishing_again_sends_nothing_and_a_new_tag_sends_the_tag_alone() {
    let (made, index, _) = multi();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    // blobs first, then the manifests, then the index, then what answers
    // /v2/, then the tag, then the list of tags
    let written = store.written();
    assert_eq!(written.len(), 11);
    assert!(written[..5].iter().all(|key| key.contains("/blobs/")));
    assert!(
        written[5..8]
            .iter()
            .all(|key| key.contains("/manifests/sha256:"))
    );
    assert_eq!(written[7], by_digest(&index));
    assert_eq!(written[8], "v2/");
    assert_eq!(written[9], "v2/acme.com/tools/app/manifests/2.0");
    assert_eq!(written[10], "v2/acme.com/tools/app/tags/list");

    store.forget();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), Vec::<String>::new());
    // nor by another registry over the same store: what answers /v2/ is
    // there, and is not written again
    let another = Registry::new(Box::new(store.clone()));
    another
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), Vec::<String>::new());

    registry
        .publish(
            &made.layout,
            Local::Named("app"),
            &r("acme.com/tools/app:stable"),
        )
        .unwrap();
    assert_eq!(
        store.written(),
        [
            "v2/acme.com/tools/app/manifests/stable",
            "v2/acme.com/tools/app/tags/list"
        ]
    );

    // under another name nothing is shared: a blob's key has the name in it
    store.forget();
    registry
        .publish(
            &made.layout,
            Local::Named("app"),
            &r("acme.com/tools/other:2.0"),
        )
        .unwrap();
    assert_eq!(store.written().len(), 10);

    // what answers /v2/ is seen to once for a registry, and not for each
    // image: one that has gone since is not asked after again by the same
    // registry, and is put back by the next
    store.inner.delete(&k("v2/")).unwrap();
    store.forget();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), Vec::<String>::new());
    assert!(!registry.has_ping().unwrap());
    Registry::new(Box::new(store.clone()))
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), ["v2/"]);
    assert!(registry.has_ping().unwrap());
}

#[test]
fn what_a_layout_has_is_not_fetched_again() {
    let (made, _, _) = multi();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    let pulled = fresh(&made.dir, "pulled");
    let only = Platforms::Only(vec![arm64()]);
    registry.pull(&reference, &only, &pulled).unwrap();
    store.forget();
    registry.pull(&reference, &only, &pulled).unwrap();
    // the tag is asked for, since it may have changed, and nothing else
    assert_eq!(store.read_keys(), ["v2/acme.com/tools/app/manifests/2.0"]);

    // the other platform is then fetched, but for the layer both have
    store.forget();
    registry.pull(&reference, &Platforms::All, &pulled).unwrap();
    let read = store.read_keys();
    assert_eq!(read.len(), 4, "{read:?}");
    assert_eq!(read.iter().filter(|key| key.contains("/blobs/")).count(), 2);
    same_blobs(&made.layout, &pulled);
}

#[test]
fn publishing_under_a_digest_writes_no_tag() {
    let (made, image) = single();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let pinned = r(&format!("{APP}@{}", image.digest));
    registry
        .publish(&made.layout, Local::Named("app"), &pinned)
        .unwrap();
    // a manifest, a configuration, two layers, and what answers /v2/
    let found = keys(&store);
    assert_eq!(found.len(), 5);
    assert_eq!(found[0], "v2/");
    assert!(
        found[1..].iter().all(|key| key.contains("sha256:")),
        "{found:?}"
    );
    assert!(registry.tags(pinned.name()).unwrap().is_empty());

    let pulled = fresh(&made.dir, "pulled");
    registry.pull(&pinned, &Platforms::All, &pulled).unwrap();
    same_blobs(&made.layout, &pulled);
    assert!(pulled.find(&pinned.to_string()).unwrap().is_some());

    // a digest that is not the image's is not what it is published under
    let other = r(&format!("{APP}@{}", Digest::of(b"another")));
    let error = registry
        .publish(&made.layout, Local::Named("app"), &other)
        .unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");
    assert_eq!(keys(&store), found);
}

#[test]
fn what_is_not_in_a_layout_is_not_published() {
    let (made, _, [arm, _]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");

    let error = registry
        .publish(&made.layout, Local::Named("nothing"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "not-found");
    let absent = Digest::of(b"absent");
    let error = registry
        .publish(&made.layout, Local::Digest(&absent), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "not-found");

    // a manifest the index names, and then a layer a manifest names
    let layer = parts(&made.layout, &arm).pop().unwrap();
    std::fs::remove_file(made.layout.blob_path(&layer.digest)).unwrap();
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "missing-content");
    std::fs::remove_file(made.layout.blob_path(&arm.digest)).unwrap();
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "missing-content");
    assert!(keys(&store).iter().all(|key| key.contains("/blobs/")));
    assert_eq!(
        registry.resolve(&reference).unwrap_err().code(),
        "not-found"
    );
}

#[test]
fn a_blob_of_a_layout_that_is_not_its_digest_is_not_published() {
    let (made, index, [arm, _]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");

    let layer = parts(&made.layout, &arm).pop().unwrap();
    let path = made.layout.blob_path(&layer.digest);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[10] ^= 1;
    std::fs::write(&path, &bytes).unwrap();

    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");
    // no tag, no list of tags, and no manifest: nothing names the blob
    let found = keys(&store);
    assert!(found.iter().all(|key| key.contains("/blobs/")), "{found:?}");
    assert!(!found.contains(&blob_of(&layer.digest)));

    // one that is another size is said to be
    bytes.push(0);
    std::fs::write(&path, &bytes).unwrap();
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");

    // and a manifest that is not its digest is not read
    let path = made.layout.blob_path(&index.digest);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.push(b'\n');
    std::fs::write(&path, &bytes).unwrap();
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");
    assert_eq!(
        registry.resolve(&reference).unwrap_err().code(),
        "not-found"
    );
}

/// What a pull that was refused leaves: nothing under the name of what was
/// refused, no file that is half written, and no name.
fn nothing_kept(layout: &Layout, refused: &Digest) {
    assert_eq!(layout.size(refused).unwrap(), None);
    let names = blobs(layout);
    assert!(names.iter().all(|name| name.len() == 64), "{names:?}");
    for name in names {
        let digest: Digest = format!("sha256:{name}").parse().unwrap();
        layout.verify(&digest).unwrap();
    }
    assert!(layout.index().unwrap().is_empty());
}

#[test]
fn a_blob_of_a_store_that_is_not_its_digest_is_not_pulled() {
    let (made, _, [arm, _]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    let layer = parts(&made.layout, &arm).pop().unwrap();
    let key = blob_of(&layer.digest);
    let good = get(&store, &key);
    let mut flipped = good.clone();
    flipped[100] ^= 0x80;
    let mut longer = good.clone();
    longer.extend_from_slice(&[0; 200_000]);
    let cases = [
        (flipped, "digest-mismatch"),
        (longer, "size-mismatch"),
        (good[..good.len() - 1].to_vec(), "size-mismatch"),
        (Vec::new(), "size-mismatch"),
    ];
    for (at, (bytes, code)) in cases.into_iter().enumerate() {
        put(&store, &key, &bytes);
        let pulled = fresh(&made.dir, &format!("pulled-{at}"));
        let error = registry
            .pull(&reference, &Platforms::All, &pulled)
            .unwrap_err();
        assert_eq!(error.code(), code, "{error}");
        nothing_kept(&pulled, &layer.digest);
    }

    // and one that is not there is said to be missing
    store.delete(&k(&key)).unwrap();
    let pulled = fresh(&made.dir, "pulled-none");
    let error = registry
        .pull(&reference, &Platforms::All, &pulled)
        .unwrap_err();
    assert_eq!(error.code(), "missing-content");
    nothing_kept(&pulled, &layer.digest);
}

#[test]
fn a_manifest_of_a_store_that_is_not_its_digest_is_not_pulled() {
    let (made, index, [arm, amd]) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    // a manifest the index names: other bytes of the same size, the other
    // platform's manifest, which is of the same size, and bytes of another
    // size
    let key = by_digest(&arm);
    let good = get(&store, &key);
    let mut flipped = good.clone();
    flipped[20] ^= 1;
    let other = get(&store, &by_digest(&amd));
    assert_eq!(other.len(), good.len());
    let mut longer = good.clone();
    longer.push(b' ');
    let cases = [
        (flipped, "digest-mismatch"),
        (other, "digest-mismatch"),
        (longer, "size-mismatch"),
        (good[..40].to_vec(), "size-mismatch"),
    ];
    for (at, (bytes, code)) in cases.into_iter().enumerate() {
        put(&store, &key, &bytes);
        let pulled = fresh(&made.dir, &format!("pulled-{at}"));
        let error = registry
            .pull(&reference, &Platforms::All, &pulled)
            .unwrap_err();
        assert_eq!(error.code(), code, "{error}");
        nothing_kept(&pulled, &arm.digest);
        assert_eq!(pulled.size(&index.digest).unwrap(), None);
    }
    store.delete(&k(&key)).unwrap();
    let pulled = fresh(&made.dir, "pulled-none");
    let error = registry
        .pull(&reference, &Platforms::All, &pulled)
        .unwrap_err();
    assert_eq!(error.code(), "missing-content");
    put(&store, &key, &good);

    // what is under a digest is checked against the digest that was asked
    // for
    let pinned = r(&format!("{APP}@{}", index.digest));
    let key = by_digest(&index);
    let mut bytes = get(&store, &key);
    bytes.push(b'\n');
    put(&store, &key, &bytes);
    assert_eq!(
        registry.resolve(&pinned).unwrap_err().code(),
        "digest-mismatch"
    );
    let pulled = fresh(&made.dir, "pulled-index");
    let error = registry
        .pull(&pinned, &Platforms::All, &pulled)
        .unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");
    nothing_kept(&pulled, &index.digest);
}

#[test]
fn what_a_tag_names_is_read_with_care() {
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:odd");
    let key = "v2/acme.com/tools/app/manifests/odd";
    let digest = Digest::of(b"config");
    let config = format!(
        r#"{{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"{digest}","size":6}}"#
    );
    let oci = media_type::OCI_MANIFEST;
    let index = media_type::OCI_INDEX;
    let manifest = |media: &str, more: &str| {
        format!(r#"{{"schemaVersion":2,{media}"config":{config},"layers":[]{more}}}"#)
    };
    let cases = [
        // a document that does not say what it is is not taken for anything
        (manifest("", ""), "invalid-manifest"),
        (
            manifest(
                r#""mediaType":"application/vnd.oci.image.config.v1+json","#,
                "",
            ),
            "unsupported-media-type",
        ),
        // a manifest that is also an index is neither
        (
            manifest(&format!(r#""mediaType":"{oci}","#), r#","manifests":[]"#),
            "invalid-manifest",
        ),
        (
            manifest(&format!(r#""mediaType":"{index}","#), r#","manifests":[]"#),
            "invalid-manifest",
        ),
        // a field that is written twice
        (
            manifest(&format!(r#""mediaType":"{oci}","#), r#","layers":[]"#),
            "invalid-manifest",
        ),
        ("not json".to_string(), "invalid-manifest"),
        // more than is taken into memory
        (" ".repeat(4 * 1024 * 1024 + 1), "too-large"),
    ];
    for (bytes, code) in cases {
        put(&store, key, bytes.as_bytes());
        let error = registry.resolve(&reference).unwrap_err();
        assert_eq!(error.code(), code, "{error}");
    }
    // and one that is sound is taken, with the media type it says
    let sound = manifest(
        &format!(r#""mediaType":"{oci}","#),
        r#","unknown":{"a":[1]}"#,
    );
    put(&store, key, sound.as_bytes());
    let (found, bytes) = registry.resolve(&reference).unwrap();
    assert_eq!(bytes, sound.as_bytes());
    assert_eq!(
        found,
        Descriptor::new(oci, Digest::of(sound.as_bytes()), sound.len() as u64)
    );
}

#[test]
fn a_manifest_is_of_the_media_type_its_index_says() {
    // an index that says a manifest is an index: what the manifest says of
    // itself is not what names it says, and it is taken for neither
    let (made, _, [arm, amd]) = multi();
    let mut entry = arm.clone();
    entry.media_type = media_type::OCI_INDEX.to_string();
    entry.platform = Some(arm64());
    let index = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_INDEX,
        "manifests": [entry],
    });
    let index = made
        .layout
        .add_manifest(&serde_json::to_vec(&index).unwrap())
        .unwrap();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:odd");
    let error = registry
        .publish(&made.layout, Local::Digest(&index.digest), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "invalid-manifest");
    assert!(keys(&store).is_empty());

    // the same from a store
    registry
        .publish(&made.layout, Local::Digest(&amd.digest), &r(APP))
        .unwrap();
    registry
        .publish(&made.layout, Local::Digest(&arm.digest), &r(APP))
        .unwrap();
    let bytes = std::fs::read(made.layout.blob_path(&index.digest)).unwrap();
    put(&store, "v2/acme.com/tools/app/manifests/odd", &bytes);
    let pulled = fresh(&made.dir, "pulled");
    let error = registry
        .pull(&reference, &Platforms::All, &pulled)
        .unwrap_err();
    assert_eq!(error.code(), "invalid-manifest");
    assert!(pulled.index().unwrap().is_empty());
}

#[test]
fn a_read_that_stops_part_of_the_way_is_taken_up_from_where_it_stopped() {
    let (made, image) = single();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:1.2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    let layer = parts(&made.layout, &image).pop().unwrap();
    assert_eq!(layer.size, 70_000);
    let key = blob_of(&layer.digest);
    *store.cut.lock().unwrap() = Some(key.clone());
    store.forget();
    let pulled = fresh(&made.dir, "pulled");
    registry.pull(&reference, &Platforms::All, &pulled).unwrap();
    same_blobs(&made.layout, &pulled);
    let read = store.read_keys();
    assert!(
        read.contains(&key) && read.contains(&format!("{key}@35000")),
        "{read:?}"
    );
}

#[test]
fn two_publishers_are_both_in_the_list_of_tags() {
    let (made, _) = single();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let name = r(APP).name().clone();
    let list = tags_key(&name);

    // another publisher adds its tag between this one's reading the list
    // and writing it: once where there was no list, and once where there
    // was one
    for (mine, theirs, both) in [
        ("1.0", r#"["0.9"]"#, vec!["0.9", "1.0"]),
        (
            "1.1",
            r#"["0.9","1.0","2.0"]"#,
            vec!["0.9", "1.0", "1.1", "2.0"],
        ),
    ] {
        let theirs = format!(r#"{{"name":"{APP}","tags":{theirs}}}"#);
        let mut raced = false;
        let key = list.clone();
        *store.before.lock().unwrap() = Some(Box::new(move |inner, written| {
            if written.as_str() == key && !std::mem::replace(&mut raced, true) {
                put(inner, &key, theirs.as_bytes());
            }
        }));
        let reference = r(&format!("{APP}:{mine}"));
        registry
            .publish(&made.layout, Local::Named("app"), &reference)
            .unwrap();
        let tags = registry.tags(&name).unwrap();
        let tags: Vec<&str> = tags.iter().map(|tag| tag.as_str()).collect();
        assert_eq!(tags, both);
    }

    // a publisher that loses every time gives up, and says so: the image
    // and its tag are published, and the list lacks the tag
    let key = list.clone();
    let mut count = 0;
    *store.before.lock().unwrap() = Some(Box::new(move |inner, written| {
        assert_eq!(written.as_str(), key);
        count += 1;
        let theirs = format!(r#"{{"name":"{APP}","tags":["other-{count}"]}}"#);
        put(inner, &key, theirs.as_bytes());
    }));
    let reference = r("acme.com/tools/app:3.0");
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "conflict");
    assert!(error.to_string().contains(&TAG_LIST_TRIES.to_string()));
    registry.resolve(&reference).unwrap();
    let tags = registry.tags(&name).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].as_str(), format!("other-{TAG_LIST_TRIES}"));

    // publishing again, with nobody in the way, adds it
    *store.before.lock().unwrap() = None;
    store.forget();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), [list]);
    assert_eq!(registry.tags(&name).unwrap().len(), 2);
}

#[test]
fn a_list_of_tags_has_tags_in_it_and_nothing_else() {
    let (made, _) = single();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let name = r(APP).name().clone();
    let key = tags_key(&name);
    assert!(registry.tags(&name).unwrap().is_empty());

    // what refers to an image is tagged sha256-<hex>, and is not listed;
    // what is no tag is passed over; and a tag is listed once
    let reserved = format!("sha256-{}", Digest::of(b"signed").hex());
    let list = format!(
        r#"{{"name":"{APP}","tags":["b","{reserved}","a","not a tag","{reserved}.sig","b",""],"more":1}}"#
    );
    put(&store, &key, list.as_bytes());
    let tags = |registry: &Registry| -> Vec<String> {
        let tags = registry.tags(&name).unwrap();
        tags.iter().map(|tag| tag.to_string()).collect()
    };
    assert_eq!(tags(&registry), ["a", "b"]);

    // publishing writes it in order, with what it had
    registry
        .publish(
            &made.layout,
            Local::Named("app"),
            &r("acme.com/tools/app:B"),
        )
        .unwrap();
    assert_eq!(
        get(&store, &key),
        br#"{"name":"acme.com/tools/app","tags":["B","a","b"]}"#
    );

    // a registry writes null where there are none
    put(
        &store,
        &key,
        br#"{"name":"acme.com/tools/app","tags":null}"#,
    );
    assert!(tags(&registry).is_empty());
    for bad in [&b"[]"[..], b"{", br#"{"tags":"latest"}"#] {
        put(&store, &key, bad);
        assert_eq!(registry.tags(&name).unwrap_err().code(), "invalid-tag-list");
        let error = registry
            .publish(&made.layout, Local::Named("app"), &r(APP))
            .unwrap_err();
        assert_eq!(error.code(), "invalid-tag-list");
    }
    put(&store, &key, " ".repeat(4 * 1024 * 1024 + 1).as_bytes());
    assert_eq!(registry.tags(&name).unwrap_err().code(), "too-large");
}

#[test]
fn a_store_that_cannot_be_opened_says_so_with_its_own_code() {
    let error = Registry::open("ftp://host/path").unwrap_err();
    assert_eq!(error.code(), "invalid-store");
    let error = Registry::open("https://host/path").unwrap_err();
    assert_eq!(error.code(), "invalid-store");
}

/// The layout that real clients were shown to pull is the layout that is
/// written here.
///
/// `spikes/static-store/serve.py` is the file server those clients pulled
/// from: it serves a directory, each file at its path, a file under
/// `manifests/` with the `mediaType` its JSON says, one under `tags/` as
/// `application/json`, and everything else as `application/octet-stream`.
/// The directory it was given was written by `mirror.py`, out of a registry.
/// So what is published into a directory must be those paths, and what that
/// server would say of each file must be what is said of the same object
/// when it is written to a bucket.
#[test]
fn a_directory_that_is_published_to_is_what_the_file_server_serves() {
    let (made, _, _) = multi();
    let root = made.dir.path().join("store");
    let on_disk = Registry::new(Box::new(FsStore::new(&root)));
    let memory = Arc::new(MemoryStore::new());
    let in_memory = Registry::new(Box::new(memory.clone()));
    let reference = r("acme.com/tools/app:2.0");
    for registry in [&on_disk, &in_memory] {
        registry
            .publish(&made.layout, Local::Named("app"), &reference)
            .unwrap();
    }

    // every file, by its path from the root as a request would have it
    fn walk(dir: &std::path::Path, root: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, found);
            } else if path.file_name().unwrap() != ".lock" {
                let relative = path.strip_prefix(root).unwrap();
                found.push(format!("/{}", relative.to_str().unwrap()));
            }
        }
    }
    let mut paths = Vec::new();
    walk(&root, &root, &mut paths);
    paths.sort();
    // the files are the objects, and all of them are under /v2/
    // but for what answers /v2/, which a directory cannot hold: the file
    // server answers that itself, and so must whatever serves a directory
    let objects: Vec<String> = keys(&memory).iter().map(|key| format!("/{key}")).collect();
    assert_eq!(objects[0], "/v2/");
    assert_eq!(paths, objects[1..]);
    assert!(root.join("v2").is_dir());
    assert!(in_memory.has_ping().unwrap());
    assert!(!on_disk.has_ping().unwrap());

    for path in paths {
        let data = std::fs::read(root.join(&path[1..])).unwrap();
        // as serve.py has it
        let kind = if path.contains("/manifests/") || path.contains("/referrers/") {
            let document: serde_json::Value = serde_json::from_slice(&data).unwrap();
            document["mediaType"].as_str().unwrap().to_string()
        } else if path.contains("/tags/") {
            "application/json".to_string()
        } else {
            "application/octet-stream".to_string()
        };
        assert_eq!(
            memory.media_type(&k(&path[1..])).unwrap(),
            Some(kind),
            "{path}"
        );
        assert_eq!(get(&memory, &path[1..]), data, "{path}");
        // as mirror.py wrote it: a manifest under its digest is the bytes
        // of that digest, and so is a blob
        if let Some((_, digest)) = path.rsplit_once('/').filter(|(_, last)| last.contains(':')) {
            assert_eq!(Digest::of(&data).as_str(), digest, "{path}");
        }
    }
    // and the list of tags is what mirror.py wrote: the name, and the tags
    let tags: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("v2/acme.com/tools/app/tags/list")).unwrap(),
    )
    .unwrap();
    assert_eq!(tags, serde_json::json!({"name": APP, "tags": ["2.0"]}));
}

#[test]
fn a_directory_is_published_to_without_what_answers_v2() {
    let (made, image) = single();
    let registry = Registry::new(Box::new(FsStore::new(made.dir.path().join("store"))));
    assert!(!registry.has_ping().unwrap());
    // twice, so that what a directory cannot hold is no error either time
    for tag in ["1.0", "1.1"] {
        let reference = r(&format!("{APP}:{tag}"));
        let published = registry
            .publish(&made.layout, Local::Named("app"), &reference)
            .unwrap();
        assert_eq!(published, image);
    }
    assert!(!registry.has_ping().unwrap());
    assert_eq!(registry.tags(r(APP).name()).unwrap().len(), 2);
}

/// How many manifests or indexes, and how many blobs, were asked of the
/// store.
fn asked(store: &Watched) -> (usize, usize) {
    let read = store.read_keys();
    let blobs = read.iter().filter(|key| key.contains("/blobs/")).count();
    (read.len() - blobs, blobs)
}

#[test]
fn a_pull_that_is_more_than_its_limits_is_refused_before_a_blob_is_asked_for() {
    // an index, two manifests, two configurations and three layers: 8
    // objects, whose layers are 9000, 5000 and 6000 bytes
    let (made, index, [arm, amd]) = multi();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    let sizes = |image: &Descriptor| -> u64 {
        let parts = parts(&made.layout, image);
        parts.iter().map(|part| part.size).sum()
    };
    let manifests = index.size + arm.size + amd.size;
    // the layer both have is counted once
    let all = manifests + sizes(&arm) + sizes(&amd) - 9000;
    let limits = |change: &dyn Fn(&mut Limits)| {
        let mut limits = Limits::none();
        change(&mut limits);
        limits
    };
    let mut at = 0;
    let mut refused = |limits: &Limits, which: &Platforms| -> (usize, usize) {
        at += 1;
        let pulled = fresh(&made.dir, &format!("refused-{at}"));
        store.forget();
        let error = registry
            .pull_within(&reference, which, &pulled, limits)
            .unwrap_err();
        assert_eq!(error.code(), "too-large", "{error}");
        // the image has no name, and what was asked for is said
        assert!(pulled.index().unwrap().is_empty());
        asked(&store)
    };
    let every = Platforms::All;

    // in all: one byte fewer than the image is, and it is refused when the
    // tag and both manifests have been read, and no blob
    assert_eq!(refused(&limits(&|l| l.total = all - 1), &every), (3, 0));
    // fewer than the tag's own bytes, and nothing more is read
    assert_eq!(
        refused(&limits(&|l| l.total = index.size - 1), &every),
        (1, 0)
    );
    // fewer than the first manifest as well, and it is not asked for
    let short = index.size + arm.size - 1;
    assert_eq!(refused(&limits(&|l| l.total = short), &every), (1, 0));
    // a blob: the largest is 9000 bytes, which the first manifest says
    assert_eq!(refused(&limits(&|l| l.blob = 8999), &every), (2, 0));
    // objects: 8, and with 7 allowed it is the last layer that is one too
    // many; with 2, the second manifest is not read
    assert_eq!(refused(&limits(&|l| l.objects = 7), &every), (3, 0));
    assert_eq!(refused(&limits(&|l| l.objects = 2), &every), (2, 0));
    assert_eq!(refused(&limits(&|l| l.objects = 0), &every), (1, 0));
    // of the platforms that are asked for, what is not asked for is not
    // counted: one platform is 5 objects
    let arm_only = Platforms::Only(vec![arm64()]);
    assert_eq!(refused(&limits(&|l| l.objects = 4), &arm_only), (2, 0));

    // exactly what the image is is allowed
    let exact = limits(&|l| {
        l.total = all;
        l.blob = 9000;
        l.objects = 8;
    });
    let pulled = fresh(&made.dir, "pulled");
    store.forget();
    registry
        .pull_within(&reference, &every, &pulled, &exact)
        .unwrap();
    assert_eq!(asked(&store), (3, 5));
    same_blobs(&made.layout, &pulled);
    let one = limits(&|l| {
        l.total = index.size + arm.size + sizes(&arm);
        l.objects = 5;
    });
    let only = fresh(&made.dir, "only");
    registry
        .pull_within(&reference, &arm_only, &only, &one)
        .unwrap();

    // what the layout has does not count against the bytes: the tag is all
    // that is fetched. It does count as an object.
    let again = limits(&|l| {
        l.total = index.size;
        l.objects = 8;
    });
    store.forget();
    registry
        .pull_within(&reference, &every, &pulled, &again)
        .unwrap();
    assert_eq!(asked(&store), (1, 0));
    let error = registry
        .pull_within(&reference, &every, &pulled, &limits(&|l| l.objects = 7))
        .unwrap_err();
    assert_eq!(error.code(), "too-large");

    // with nothing said there are limits, and they are finite
    let default = Limits::default();
    assert_eq!(default.blob, 16 << 30);
    assert_eq!(default.total, 64 << 30);
    assert_eq!(default.objects, 10_000);
    assert_eq!(Limits::none().total, u64::MAX);
}

#[test]
fn a_blob_that_is_sent_with_more_than_it_is_said_to_be_is_cut_off() {
    let (made, image) = single();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:1.2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    // the store has 64 MiB more to send after the layer's 70 000 bytes
    let layer = parts(&made.layout, &image).pop().unwrap();
    *store.flood.lock().unwrap() = Some(blob_of(&layer.digest));
    let pulled = fresh(&made.dir, "pulled");
    let error = registry
        .pull(&reference, &Platforms::All, &pulled)
        .unwrap_err();
    assert_eq!(error.code(), "size-mismatch", "{error}");
    // none of it was taken: reading stopped at the first of it
    assert_eq!(*store.flooded.lock().unwrap(), 1);
    nothing_kept(&pulled, &layer.digest);
}

#[test]
fn a_manifest_is_written_with_its_digest_beside_it() {
    let (made, index, [arm, amd]) = multi();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    let said = |key: &str| store.inner.metadata(&k(key)).unwrap().unwrap();
    let digest_of = |key: &str| {
        let bytes = get(&store.inner, key);
        [(
            "docker-content-digest".to_string(),
            Digest::of(&bytes).to_string(),
        )]
        .into()
    };

    // every manifest and index, under its tag and under its digest, says
    // the digest of its bytes; a blob, the list of tags and what answers
    // /v2/ say nothing
    let tag = "v2/acme.com/tools/app/manifests/2.0";
    let mut manifests = vec![tag.to_string()];
    manifests.extend([&index, &arm, &amd].map(by_digest));
    for key in keys(&store.inner) {
        match manifests.contains(&key) {
            true => assert_eq!(said(&key), digest_of(&key), "{key}"),
            false => assert!(said(&key).is_empty(), "{key}"),
        }
    }
    assert_eq!(said(tag)["docker-content-digest"], index.digest.to_string());
    assert_eq!(ooci::DIGEST_METADATA, "docker-content-digest");

    // a tag that is the same bytes and does not say their digest, as one
    // that an earlier publish wrote, is written again; a manifest under its
    // digest that is there is not
    put(&store.inner, tag, &get(&store.inner, tag));
    put(
        &store.inner,
        &by_digest(&arm),
        &get(&store.inner, &by_digest(&arm)),
    );
    assert!(said(tag).is_empty());
    store.forget();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), [tag]);
    assert_eq!(said(tag), digest_of(tag));
    assert!(said(&by_digest(&arm)).is_empty());
    // and then nothing is
    store.forget();
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    assert_eq!(store.written(), Vec::<String>::new());

    // a blob that is copied from another image says nothing either
    let mut options = ooci::PublishOptions::default();
    options.copy_from = vec![reference.name().clone()];
    let other = r("acme.com/tools/other:2.0");
    registry
        .publish_with(&made.layout, Local::Named("app"), &other, &options)
        .unwrap();
    for key in keys(&store.inner) {
        if key.starts_with("v2/acme.com/tools/other/") {
            let manifest = key.contains("/manifests/");
            assert_eq!(!said(&key).is_empty(), manifest, "{key}");
        }
    }
}
