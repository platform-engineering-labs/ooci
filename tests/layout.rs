//! An OCI image layout in a directory.

mod common;

use common::{arm64, blob, blobs, empty, image, layer, single};
use ooci::{Descriptor, Digest, Layout, REF_NAME, media_type};
use serde_json::{Value, json};

fn json_of(path: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_layout_is_made_as_the_specification_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("a/b/layout");
    let layout = Layout::create(&root).unwrap();
    assert_eq!(layout.root(), root);
    assert_eq!(
        json_of(&root.join("oci-layout")),
        json!({"imageLayoutVersion": "1.0.0"})
    );
    assert_eq!(
        json_of(&root.join("index.json")),
        json!({"schemaVersion": 2, "mediaType": media_type::OCI_INDEX, "manifests": []})
    );
    assert!(root.join("blobs/sha256").is_dir());
    assert!(layout.index().unwrap().is_empty());
    assert_eq!(layout.find("app").unwrap(), None);

    // one that is there is opened as it is, by making it and by opening it
    let image = image(&layout, &arm64(), &[layer("a", 10)]);
    layout.set_ref("app", &image).unwrap();
    for again in [Layout::create(&root).unwrap(), Layout::open(&root).unwrap()] {
        assert_eq!(again.find("app").unwrap().unwrap().digest, image.digest);
    }
}

#[test]
fn what_is_not_a_layout_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    let code = |result: ooci::Result<Layout>| result.unwrap_err().code();

    assert_eq!(code(Layout::open(at("absent"))), "invalid-layout");
    std::fs::create_dir(at("empty")).unwrap();
    assert_eq!(code(Layout::open(at("empty"))), "invalid-layout");
    // a directory with something else in it is not made one
    std::fs::create_dir(at("full")).unwrap();
    std::fs::write(at("full").join("notes.txt"), b"mine").unwrap();
    assert_eq!(code(Layout::create(at("full"))), "invalid-layout");
    assert_eq!(std::fs::read_dir(at("full")).unwrap().count(), 1);

    let made = |name: &str| Layout::create(at(name)).unwrap();
    made("version");
    std::fs::write(
        at("version").join("oci-layout"),
        br#"{"imageLayoutVersion":"2.0.0"}"#,
    )
    .unwrap();
    assert_eq!(code(Layout::open(at("version"))), "invalid-layout");
    made("marker");
    std::fs::write(at("marker").join("oci-layout"), b"[]").unwrap();
    assert_eq!(code(Layout::open(at("marker"))), "invalid-layout");
    made("no-index");
    std::fs::remove_file(at("no-index").join("index.json")).unwrap();
    assert_eq!(code(Layout::open(at("no-index"))), "invalid-layout");
    made("index");
    std::fs::write(
        at("index").join("index.json"),
        br#"{"schemaVersion":1,"manifests":[]}"#,
    )
    .unwrap();
    assert_eq!(code(Layout::open(at("index"))), "invalid-layout");
    made("large");
    let large = format!(
        r#"{{"schemaVersion":2,"manifests":[]{}}}"#,
        " ".repeat(4 << 20)
    );
    std::fs::write(at("large").join("index.json"), large).unwrap();
    assert_eq!(code(Layout::open(at("large"))), "too-large");
    made("blobs");
    std::fs::remove_dir_all(at("blobs").join("blobs")).unwrap();
    std::fs::write(at("blobs").join("blobs"), b"a file").unwrap();
    assert_eq!(code(Layout::open(at("blobs"))), "invalid-layout");
}

/// A layout that somebody else made may have links in it that lead out of
/// it. None is followed: not to write a blob somewhere else, and not to read
/// a file that is no blob.
#[cfg(unix)]
#[test]
fn a_link_in_a_layout_is_not_followed() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let bytes = b"a secret";
    std::fs::write(outside.join("secret"), bytes).unwrap();
    let digest = Digest::of(bytes);

    // the directory of the blobs
    let root = dir.path().join("dir");
    let layout = Layout::create(&root).unwrap();
    std::fs::remove_dir(root.join("blobs/sha256")).unwrap();
    symlink(&outside, root.join("blobs/sha256")).unwrap();
    assert_eq!(Layout::open(&root).unwrap_err().code(), "invalid-layout");
    let error = layout.add_blob(&digest, &mut &bytes[..]).unwrap_err();
    assert_eq!(error.code(), "invalid-layout");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);

    // a blob
    let root = dir.path().join("blob");
    let layout = Layout::create(&root).unwrap();
    symlink(outside.join("secret"), layout.blob_path(&digest)).unwrap();
    assert_eq!(layout.size(&digest).unwrap_err().code(), "invalid-layout");
    assert_eq!(layout.verify(&digest).unwrap_err().code(), "invalid-layout");
    assert_eq!(
        layout.document(&digest).unwrap_err().code(),
        "invalid-layout"
    );

    // index.json and oci-layout
    for name in ["index.json", "oci-layout"] {
        let root = dir.path().join(name);
        Layout::create(&root).unwrap();
        std::fs::rename(root.join(name), outside.join(name)).unwrap();
        symlink(outside.join(name), root.join(name)).unwrap();
        assert_eq!(Layout::open(&root).unwrap_err().code(), "invalid-layout");
    }
}

#[test]
fn a_blob_takes_its_name_only_if_it_is_its_digest() {
    let made = empty();
    let layout = &made.layout;
    let bytes = layer("some bytes ", 100_000);
    let digest = Digest::of(&bytes);
    assert_eq!(layout.size(&digest).unwrap(), None);
    assert_eq!(layout.verify(&digest).unwrap_err().code(), "not-found");

    // other bytes are not kept, under that name or any other
    let error = layout.add_blob(&digest, &mut &bytes[1..]).unwrap_err();
    assert_eq!(error.code(), "digest-mismatch");
    assert_eq!(layout.size(&digest).unwrap(), None);
    assert!(blobs(layout).is_empty());

    assert_eq!(layout.add_blob(&digest, &mut &bytes[..]).unwrap(), 100_000);
    assert_eq!(layout.size(&digest).unwrap(), Some(100_000));
    assert_eq!(layout.verify(&digest).unwrap(), 100_000);
    assert_eq!(std::fs::read(layout.blob_path(&digest)).unwrap(), bytes);
    assert_eq!(
        layout.blob_path(&digest),
        layout.root().join("blobs/sha256").join(digest.hex())
    );
    assert_eq!(blobs(layout), [digest.hex()]);

    // a blob that was changed where it lies is found out when it is read
    std::fs::write(layout.blob_path(&digest), b"other").unwrap();
    assert_eq!(
        layout.verify(&digest).unwrap_err().code(),
        "digest-mismatch"
    );
}

#[test]
fn a_manifest_is_added_as_the_bytes_it_is() {
    let made = empty();
    let layout = &made.layout;
    let config = blob(layout, "application/vnd.oci.image.config.v1+json", b"{}");
    // spaces, an order of its own and a field nobody knows: all of it is
    // kept, since the digest is of these bytes
    let text = format!(
        "{{ \"layers\" : [],\n  \"x-unknown\": [1, {{\"a\": null}}],\n \"mediaType\": \"{}\", \"config\": {}, \"schemaVersion\": 2 }}\n",
        media_type::DOCKER_MANIFEST,
        serde_json::to_string(&config).unwrap()
    );
    let added = layout.add_manifest(text.as_bytes()).unwrap();
    let wanted = Descriptor::new(
        media_type::DOCKER_MANIFEST,
        Digest::of(text.as_bytes()),
        text.len() as u64,
    );
    assert_eq!(added, wanted);
    assert_eq!(
        std::fs::read(layout.blob_path(&added.digest)).unwrap(),
        text.as_bytes()
    );
    let document = layout.document(&added.digest).unwrap();
    assert_eq!(document.bytes(), text.as_bytes());
    assert_eq!(document.as_manifest().unwrap().config, config);

    // what is not a manifest is not added as one
    let error = layout.add_manifest(b"{}").unwrap_err();
    assert_eq!(error.code(), "invalid-manifest");
    assert_eq!(blobs(layout).len(), 2);
    // and a blob that is no manifest is not read as one
    assert_eq!(
        layout.document(&config.digest).unwrap_err().code(),
        "invalid-manifest"
    );
}

#[test]
fn a_name_is_given_and_given_again() {
    let (made, first) = single();
    let layout = &made.layout;
    let second = image(layout, &arm64(), &[layer("another", 10)]);

    // what another tool wrote in index.json stays
    let path = layout.root().join("index.json");
    let mut index = json_of(&path);
    index["annotations"] = json!({"org.example": "kept"});
    index["manifests"][0]["x-unknown"] = json!(true);
    index["manifests"].as_array_mut().unwrap().push(json!({
        "mediaType": "application/vnd.example.other+json",
        "digest": Digest::of(b"other"),
        "size": 5,
    }));
    std::fs::write(&path, index.to_string()).unwrap();

    layout.set_ref("acme.com/tools/app:_odd", &second).unwrap();
    layout.set_ref("stable", &first).unwrap();
    assert_eq!(layout.find("app").unwrap().unwrap().digest, first.digest);
    assert_eq!(layout.find("stable").unwrap().unwrap().digest, first.digest);
    let odd = layout.find("acme.com/tools/app:_odd").unwrap().unwrap();
    assert_eq!(odd.digest, second.digest);
    assert_eq!(layout.index().unwrap().len(), 4);

    // a name that is given again names the other, and the first loses it
    layout.set_ref("stable", &second).unwrap();
    assert_eq!(
        layout.find("stable").unwrap().unwrap().digest,
        second.digest
    );
    assert_eq!(layout.index().unwrap().len(), 4);
    let index = json_of(&path);
    assert_eq!(index["annotations"]["org.example"], "kept");
    assert_eq!(index["manifests"][0]["x-unknown"], true);
    assert_eq!(index["manifests"][0]["annotations"][REF_NAME], "app");
    assert_eq!(index["manifests"][1]["size"], 5);
    assert_eq!(index["manifests"][3]["annotations"][REF_NAME], "stable");
    assert_eq!(index["manifests"][3]["mediaType"], media_type::OCI_MANIFEST);

    assert_eq!(
        layout.set_ref("", &first).unwrap_err().code(),
        "invalid-ref-name"
    );
    let absent = Descriptor::new(media_type::OCI_MANIFEST, Digest::of(b"absent"), 6);
    assert_eq!(
        layout.set_ref("absent", &absent).unwrap_err().code(),
        "missing-content"
    );
    assert_eq!(layout.index().unwrap().len(), 4);
}
