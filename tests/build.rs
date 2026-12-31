//! An image built from layers, an index of several platforms, a platform
//! added to a tag in a store, a layout as a tar, and blobs copied in a store.

mod common;

use common::{Watched, amd64, arm64, empty, get, keys};
use ooci::ostore::{MemoryStore, Size, Source};
use ooci::{
    CONFIG_MEDIA_TYPE, Descriptor, Digest, Entry, History, ImageBuilder, ImageConfig, LayerOptions,
    Layout, Local, Platform, Platforms, PublishOptions, Reference, Registry, SaveOptions,
    media_type, tags_key,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn r(text: &str) -> Reference {
    text.parse().unwrap()
}

const APP: &str = "acme.com/tools/app";

/// A layer with one file in it, `path`, whose contents are `contents`.
fn layer(layout: &Layout, path: &str, contents: &[u8]) -> ooci::Layer {
    let entries = vec![Entry::file(path, 0o755, contents.len() as u64, contents)];
    layout.add_layer(entries, &LayerOptions::default()).unwrap()
}

/// A small image for `platform` in `layout`: a layer every platform has,
/// and one of its own.
fn small(layout: &Layout, platform: &Platform) -> Descriptor {
    let mut config = ImageConfig::default();
    config.entrypoint = Some(vec!["/usr/bin/app".to_string()]);
    ImageBuilder::new(platform.clone())
        .layer(layer(
            layout,
            "usr/share/app/data",
            b"the same for every platform",
        ))
        .layer(layer(
            layout,
            "usr/bin/app",
            platform.to_string().as_bytes(),
        ))
        .config(config)
        .build(layout)
        .unwrap()
}

fn json_of(layout: &Layout, digest: &Digest) -> Value {
    serde_json::from_slice(&std::fs::read(layout.blob_path(digest)).unwrap()).unwrap()
}

#[test]
fn an_image_is_built_and_is_the_same_bytes_when_it_is_built_again() {
    let build = |layout: &Layout| {
        let mut config = ImageConfig::default();
        config.user = Some("1000:1000".to_string());
        config.entrypoint = Some(vec!["/usr/bin/app".into(), "--serve".into()]);
        config.cmd = Some(vec!["--port".into(), "8080".into()]);
        config.env = vec!["PATH=/usr/bin".into(), "MODE=production".into()];
        config.working_dir = Some("/srv".into());
        config.exposed_ports = ["8080/tcp".to_string(), "53/udp".to_string()].into();
        config.volumes = ["/data".to_string()].into();
        config.labels = [("org.example.team".to_string(), "tools".to_string())].into();
        config.stop_signal = Some("SIGINT".into());
        ImageBuilder::new(Platform::new("linux", "arm").variant("v6"))
            .layer_with(
                layer(layout, "usr/bin/app", b"the program"),
                History::by("a package: app"),
            )
            .history(History::by("set how it is run"))
            .layer(layer(layout, "etc/app.conf", b"port = 8080\n"))
            .config(config)
            .build(layout)
            .unwrap()
    };
    let made = empty();
    let image = build(&made.layout);
    assert_eq!(image.media_type, media_type::OCI_MANIFEST);
    assert_eq!(image.platform.as_ref().unwrap().to_string(), "linux/arm/v6");

    // again, in another layout: the same bytes, and so the same digest
    let other = empty();
    assert_eq!(build(&other.layout), image);
    common::same_blobs(&made.layout, &other.layout);

    // the manifest, as the image specification has one
    let manifest = json_of(&made.layout, &image.digest);
    assert_eq!(manifest["schemaVersion"], 2);
    assert_eq!(manifest["mediaType"], media_type::OCI_MANIFEST);
    assert_eq!(manifest["config"]["mediaType"], CONFIG_MEDIA_TYPE);
    let layers = manifest["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 2);
    assert!(
        layers
            .iter()
            .all(|layer| layer["mediaType"] == ooci::LAYER_GZIP_MEDIA_TYPE)
    );

    // and the configuration
    let document = made.layout.document(&image.digest).unwrap();
    let config_digest = &document.as_manifest().unwrap().config.digest;
    let config = json_of(&made.layout, config_digest);
    let diff_ids: Vec<String> = document
        .as_manifest()
        .unwrap()
        .layers
        .iter()
        .map(|layer| made.layout.layer(layer).unwrap().diff_id.to_string())
        .collect();
    let epoch = "1970-01-01T00:00:00Z";
    assert_eq!(
        config,
        json!({
            "architecture": "arm",
            "os": "linux",
            "variant": "v6",
            "created": epoch,
            "config": {
                "User": "1000:1000",
                "Entrypoint": ["/usr/bin/app", "--serve"],
                "Cmd": ["--port", "8080"],
                "Env": ["PATH=/usr/bin", "MODE=production"],
                "WorkingDir": "/srv",
                "ExposedPorts": {"53/udp": {}, "8080/tcp": {}},
                "Volumes": {"/data": {}},
                "Labels": {"org.example.team": "tools"},
                "StopSignal": "SIGINT",
            },
            "rootfs": {"type": "layers", "diff_ids": diff_ids},
            "history": [
                {"created": epoch, "created_by": "a package: app"},
                {"created": epoch, "created_by": "set how it is run", "empty_layer": true},
                {"created": epoch},
            ],
        })
    );
    // its names are in the order of their bytes, with no space
    let text = std::fs::read_to_string(made.layout.blob_path(config_digest)).unwrap();
    assert!(
        text.starts_with(
            r#"{"architecture":"arm","config":{"Cmd":["--port","8080"],"Entrypoint":"#
        ),
        "{text}"
    );
    assert_eq!(
        made.layout.platform_of(&image.digest).unwrap(),
        image.platform.clone().unwrap()
    );

    // made at another time it is another image, and at the same time the
    // same
    let at = |seconds: u64| {
        ImageBuilder::new(arm64())
            .layer(layer(&made.layout, "a", b"a"))
            .created(seconds)
            .build(&made.layout)
            .unwrap()
    };
    assert_ne!(at(1_800_000_000), at(0));
    assert_eq!(at(1_800_000_000), at(1_800_000_000));
    let config = &made.layout.document(&at(1_800_000_000).digest).unwrap();
    let config = json_of(&made.layout, &config.as_manifest().unwrap().config.digest);
    assert_eq!(config["created"], "2027-01-15T08:00:00Z");
    assert_eq!(config["history"][0]["created"], "2027-01-15T08:00:00Z");
    assert_eq!(config.get("config"), None);

    // a layer the layout does not have is not built on
    let absent = ooci::Layer::clone(&layer(&other.layout, "only/there", b"x"));
    let error = ImageBuilder::new(arm64())
        .layer(absent)
        .build(&made.layout)
        .unwrap_err();
    assert_eq!(error.code(), "missing-content");
    // and an image with no layers is one
    let bare = ImageBuilder::new(amd64()).build(&made.layout).unwrap();
    assert_eq!(json_of(&made.layout, &bare.digest)["layers"], json!([]));
}

#[test]
fn an_image_is_built_on_a_base_image() {
    let made = empty();
    let layout = &made.layout;
    let mut config = ImageConfig::default();
    config.entrypoint = Some(vec!["/bin/base".into()]);
    config.cmd = Some(vec!["--base".into()]);
    config.env = vec!["PATH=/bin".into(), "LANG=C".into()];
    config.labels = [
        ("base".to_string(), "yes".to_string()),
        ("both".to_string(), "base".to_string()),
    ]
    .into();
    config.exposed_ports = ["80/tcp".to_string()].into();
    config.user = Some("nobody".into());
    let base = ImageBuilder::new(arm64().variant("v9"))
        .layer_with(layer(layout, "bin/base", b"base"), History::by("the base"))
        .history(History::by("configured"))
        .config(config)
        .created(100)
        .build(layout)
        .unwrap();
    let base_manifest = layout.document(&base.digest).unwrap();
    let base_layers = base_manifest.as_manifest().unwrap().layers.clone();
    let config_of = |image: &Descriptor| {
        let document = layout.document(&image.digest).unwrap();
        json_of(layout, &document.as_manifest().unwrap().config.digest)
    };
    let base_config = config_of(&base);

    let mut config = ImageConfig::default();
    config.env = vec!["LANG=en_US.UTF-8".into(), "APP=1".into()];
    config.labels = [("both".to_string(), "top".to_string())].into();
    config.exposed_ports = ["443/tcp".to_string()].into();
    config.working_dir = Some("/srv".into());
    let top = layer(layout, "usr/bin/app", b"app");
    let image = ImageBuilder::new(arm64())
        .base(&base.digest)
        .layer_with(top.clone(), History::by("the app"))
        .config(config)
        .created(200)
        .build(layout)
        .unwrap();

    // the layers are the base's and then the new one
    let manifest = layout.document(&image.digest).unwrap();
    let mut layers = base_layers.clone();
    layers.push(top.descriptor.clone());
    assert_eq!(manifest.as_manifest().unwrap().layers, layers);
    let config = config_of(&image);
    let mut diff_ids = base_config["rootfs"]["diff_ids"]
        .as_array()
        .unwrap()
        .clone();
    diff_ids.push(top.diff_id.to_string().into());
    assert_eq!(config["rootfs"]["diff_ids"], Value::from(diff_ids));
    // the history is the base's, as it was, and then the new
    assert_eq!(
        config["history"],
        json!([
            {"created": "1970-01-01T00:01:40Z", "created_by": "the base"},
            {"created": "1970-01-01T00:01:40Z", "created_by": "configured", "empty_layer": true},
            {"created": "1970-01-01T00:03:20Z", "created_by": "the app"},
        ])
    );
    assert_eq!(config["created"], "1970-01-01T00:03:20Z");
    // the configuration is the base's with what is said here: a variable
    // in place of the one of its name, labels and ports of both, and what
    // is run as the base runs it
    assert_eq!(
        config["config"],
        json!({
            "User": "nobody",
            "Entrypoint": ["/bin/base"],
            "Cmd": ["--base"],
            "Env": ["PATH=/bin", "LANG=en_US.UTF-8", "APP=1"],
            "Labels": {"base": "yes", "both": "top"},
            "ExposedPorts": {"80/tcp": {}, "443/tcp": {}},
            "WorkingDir": "/srv",
        })
    );
    // the variant is the base's where none is asked for
    assert_eq!(
        (config["os"].as_str(), config["variant"].as_str()),
        (Some("linux"), Some("v9"))
    );

    // an entrypoint that is said with no cmd takes the base's cmd away
    let mut run = ImageConfig::default();
    run.entrypoint = Some(vec!["/usr/bin/app".into()]);
    let image = ImageBuilder::new(arm64())
        .base(&base.digest)
        .config(run)
        .build(layout)
        .unwrap();
    let config = config_of(&image);
    assert_eq!(config["config"]["Entrypoint"], json!(["/usr/bin/app"]));
    assert_eq!(config["config"].get("Cmd"), None);
    assert_eq!(
        layout
            .document(&image.digest)
            .unwrap()
            .as_manifest()
            .unwrap()
            .layers,
        base_layers
    );

    // a base for another platform is refused, and so is another variant
    for other in [
        amd64(),
        Platform::new("windows", "arm64"),
        arm64().variant("v7"),
    ] {
        let error = ImageBuilder::new(other)
            .base(&base.digest)
            .build(layout)
            .unwrap_err();
        assert_eq!(error.code(), "wrong-platform", "{error}");
    }
    assert!(
        ImageBuilder::new(arm64().variant("v8"))
            .base(&base.digest)
            .build(layout)
            .is_ok()
    );
    // a base that is an index is taken for its manifest of the platform
    let other = small(layout, &amd64());
    let index = layout.add_index(&[other, base.clone()]).unwrap();
    let on_index = ImageBuilder::new(arm64())
        .base(&index.digest)
        .layer(top.clone())
        .build(layout)
        .unwrap();
    assert_eq!(
        layout
            .document(&on_index.digest)
            .unwrap()
            .as_manifest()
            .unwrap()
            .layers,
        layers
    );
    let error = ImageBuilder::new(Platform::new("linux", "riscv64"))
        .base(&index.digest)
        .build(layout)
        .unwrap_err();
    assert_eq!(error.code(), "no-matching-platform");
    // a base that is not there, and one whose configuration is not one
    let absent = Digest::of(b"absent");
    assert_eq!(
        ImageBuilder::new(arm64())
            .base(&absent)
            .build(layout)
            .unwrap_err()
            .code(),
        "not-found"
    );
    for odd in [
        &b"{}"[..],
        br#"{"os":"linux","architecture":"arm64"}"#,
        b"not json",
    ] {
        let config = common::blob(layout, CONFIG_MEDIA_TYPE, odd);
        let manifest = json!({
            "schemaVersion": 2,
            "mediaType": media_type::OCI_MANIFEST,
            "config": config,
            "layers": [base_layers[0]],
        });
        let broken = layout
            .add_manifest(manifest.to_string().as_bytes())
            .unwrap();
        let error = ImageBuilder::new(arm64())
            .base(&broken.digest)
            .build(layout)
            .unwrap_err();
        assert_eq!(error.code(), "invalid-config", "{error}");
    }
}

#[test]
fn an_index_is_made_of_images_for_several_platforms() {
    let made = empty();
    let layout = &made.layout;
    let (arm, amd) = (small(layout, &arm64()), small(layout, &amd64()));
    let index = layout.add_index(&[arm.clone(), amd.clone()]).unwrap();
    assert_eq!(index.media_type, media_type::OCI_INDEX);
    assert_eq!(
        json_of(layout, &index.digest),
        json!({
            "schemaVersion": 2,
            "mediaType": media_type::OCI_INDEX,
            "manifests": [amd, arm],
        })
    );
    // the same manifests are the same index, in whatever order they are
    // given: they are listed in the order of their platforms
    assert_eq!(
        layout.add_index(&[arm.clone(), amd.clone()]).unwrap(),
        index
    );
    assert_eq!(
        layout.add_index(&[amd.clone(), arm.clone()]).unwrap(),
        index
    );
    // written in one way: with no space, and its names in the order of
    // their bytes
    let text = std::fs::read_to_string(layout.blob_path(&index.digest)).unwrap();
    assert!(
        text.starts_with(r#"{"manifests":[{"digest":"sha256:"#),
        "{text}"
    );
    assert!(text.ends_with(
        r#"],"mediaType":"application/vnd.oci.image.index.v1+json","schemaVersion":2}"#
    ));

    // and it is the index that a tag becomes when the same manifests are
    // added to it one at a time, in either order: an image that one machine
    // builds and one that runners put together are one digest, which one
    // signature covers
    for (first, second) in [(&arm, &amd), (&amd, &arm)] {
        let store = Arc::new(MemoryStore::new());
        let registry = Registry::new(Box::new(store.clone()));
        let reference = r("acme.com/tools/app:1.0");
        registry
            .add_platform(layout, Local::Digest(&first.digest), &reference)
            .unwrap();
        let added = registry
            .add_platform(layout, Local::Digest(&second.digest), &reference)
            .unwrap();
        assert_eq!(added, index);
        let tagged = get(&*store, "v2/acme.com/tools/app/manifests/1.0");
        assert_eq!(tagged, text.as_bytes());
        // published in one go over it, nothing of the index is written
        let before = keys(&*store);
        registry
            .publish(layout, Local::Digest(&index.digest), &reference)
            .unwrap();
        assert_eq!(keys(&*store), before);
    }
    // an index in another order is added as the bytes it is
    let given =
        json!({"schemaVersion": 2, "mediaType": media_type::OCI_INDEX, "manifests": [arm, amd]});
    let other = layout.add_manifest(given.to_string().as_bytes()).unwrap();
    assert_ne!(other, index);

    // a manifest that is given with no platform has the one its
    // configuration says
    let mut bare = arm.clone();
    bare.platform = None;
    assert_eq!(layout.add_index(&[bare, amd.clone()]).unwrap(), index);

    // it is published with a name as any image is, and pulled for one
    // platform or all
    layout.set_ref("app", &index).unwrap();
    let registry = Registry::new(Box::new(Arc::new(MemoryStore::new())));
    registry
        .publish(layout, Local::Named("app"), &r("acme.com/tools/app:1.0"))
        .unwrap();
    let pulled = Layout::create(made.dir.path().join("pulled")).unwrap();
    let only = Platforms::Only(vec![amd64()]);
    registry
        .pull(&r("acme.com/tools/app:1.0"), &only, &pulled)
        .unwrap();
    assert!(
        pulled.size(&amd.digest).unwrap().is_some() && pulled.size(&arm.digest).unwrap().is_none()
    );

    // two of one platform, one that is not there, and an index in an index
    let twin = ImageBuilder::new(arm64()).build(layout).unwrap();
    let error = layout.add_index(&[arm.clone(), twin]).unwrap_err();
    assert_eq!(error.code(), "duplicate-platform");
    let absent = Descriptor::new(media_type::OCI_MANIFEST, Digest::of(b"absent"), 6);
    assert_eq!(
        layout.add_index(&[absent]).unwrap_err().code(),
        "missing-content"
    );
    assert_eq!(
        layout.add_index(&[index]).unwrap_err().code(),
        "invalid-manifest"
    );
}

/// The digests an index in a store lists, with the platform of each.
fn listed(store: &dyn ooci::ostore::Source, key: &str) -> Vec<(String, String)> {
    let index: Value = serde_json::from_slice(&get(store, key)).unwrap();
    assert_eq!(index["mediaType"], media_type::OCI_INDEX);
    let entries = index["manifests"].as_array().unwrap();
    let each = |entry: &Value| {
        let platform: Platform = serde_json::from_value(entry["platform"].clone()).unwrap();
        (
            platform.to_string(),
            entry["digest"].as_str().unwrap().to_string(),
        )
    };
    entries.iter().map(each).collect()
}

#[test]
fn a_platform_is_added_to_a_tag_in_a_store() {
    let made = empty();
    let layout = &made.layout;
    let (arm, amd) = (small(layout, &arm64()), small(layout, &amd64()));
    layout.set_ref("arm", &arm).unwrap();
    let reference = r("acme.com/tools/app:1.0");
    let tag = "v2/acme.com/tools/app/manifests/1.0";
    let pair =
        |platform: &str, image: &Descriptor| (platform.to_string(), image.digest.to_string());

    // each runner has its own platform and nothing of the other: in either
    // order, the tag ends up as an index that lists both
    let mut indexes = Vec::new();
    for first_is_arm in [true, false] {
        let store = Arc::new(MemoryStore::new());
        let registry = Registry::new(Box::new(store.clone()));
        let (first, second) = if first_is_arm {
            (&arm, &amd)
        } else {
            (&amd, &arm)
        };
        let one = registry
            .add_platform(layout, Local::Digest(&first.digest), &reference)
            .unwrap();
        assert_eq!(one.media_type, media_type::OCI_INDEX);
        assert_eq!(listed(&*store, tag).len(), 1);
        let both = registry
            .add_platform(layout, Local::Digest(&second.digest), &reference)
            .unwrap();
        // in the order of their platforms, whichever was first
        let expected = vec![pair("linux/amd64", &amd), pair("linux/arm64", &arm)];
        indexes.push(both.clone());
        assert_eq!(listed(&*store, tag), expected);
        // the tag is the index, which is also under its digest, and each
        // index it was before is still under its own
        let (found, bytes) = registry.resolve(&reference).unwrap();
        assert_eq!(found, both);
        assert_eq!(
            bytes,
            get(&*store, &format!("v2/{APP}/manifests/{}", both.digest))
        );
        let earlier = common::k(&format!("v2/{APP}/manifests/{}", one.digest));
        assert_ne!(store.size(&earlier).unwrap(), Size::Missing);
        assert_eq!(
            store.cache_control(&common::k(tag)).as_deref(),
            Some("no-cache")
        );
        assert_eq!(
            store.media_type(&common::k(tag)).unwrap().as_deref(),
            Some(media_type::OCI_INDEX)
        );
        // the tag and the index under its digest each say that digest
        // beside them
        for key in [
            tag.to_string(),
            format!("v2/{APP}/manifests/{}", both.digest),
        ] {
            let said = store.metadata(&common::k(&key)).unwrap().unwrap();
            assert_eq!(
                said.get("docker-content-digest"),
                Some(&both.digest.to_string()),
                "{key}"
            );
        }
        // the list of tags has the tag, once
        assert_eq!(
            get(&*store, &tags_key(reference.name())),
            br#"{"name":"acme.com/tools/app","tags":["1.0"]}"#
        );
        // and what answers /v2/ is there
        assert!(registry.has_ping().unwrap());
        // it is pulled whole
        let pulled =
            Layout::create(made.dir.path().join(format!("pulled-{first_is_arm}"))).unwrap();
        registry.pull(&reference, &Platforms::All, &pulled).unwrap();
        for image in [&arm, &amd] {
            assert!(pulled.document(&image.digest).is_ok());
        }

        // added again, nothing is written
        let before = keys(&*store);
        assert_eq!(
            registry
                .add_platform(layout, Local::Named("arm"), &reference)
                .unwrap(),
            both
        );
        assert_eq!(keys(&*store), before);

        // a new build of a platform takes the place of the old one, where
        // it was, and the other platform stays listed
        let mut config = ImageConfig::default();
        config.cmd = Some(vec!["new".into()]);
        let newer = ImageBuilder::new(arm64())
            .config(config)
            .build(layout)
            .unwrap();
        let replaced = registry
            .add_platform(layout, Local::Digest(&newer.digest), &reference)
            .unwrap();
        assert_ne!(replaced, both);
        let expected = vec![pair("linux/amd64", &amd), pair("linux/arm64", &newer)];
        assert_eq!(listed(&*store, tag), expected);
    }

    // the same platforms are the same index, and the same digest, whichever
    // runner was first
    assert_eq!(indexes[0], indexes[1]);

    // a tag that is one image, published plainly, becomes an index of that
    // image and the one that is added
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    registry
        .publish(layout, Local::Named("arm"), &reference)
        .unwrap();
    assert_eq!(
        registry.resolve(&reference).unwrap().0.media_type,
        media_type::OCI_MANIFEST
    );
    registry
        .add_platform(layout, Local::Digest(&amd.digest), &reference)
        .unwrap();
    assert_eq!(
        listed(&*store, tag),
        [pair("linux/amd64", &amd), pair("linux/arm64", &arm)]
    );
    // and one of the same platform is replaced
    registry
        .publish(layout, Local::Named("arm"), &reference)
        .unwrap();
    let newer = ImageBuilder::new(arm64()).created(5).build(layout).unwrap();
    registry
        .add_platform(layout, Local::Digest(&newer.digest), &reference)
        .unwrap();
    assert_eq!(listed(&*store, tag), [pair("linux/arm64", &newer)]);
    // a plain publish is the last writer, and wins: the tag is what it
    // published and nothing else
    registry
        .publish(layout, Local::Named("arm"), &reference)
        .unwrap();
    assert_eq!(registry.resolve(&reference).unwrap().0, {
        let mut plain = arm.clone();
        plain.platform = None;
        plain
    });

    // what an index has that is not its manifests, and what its entries
    // have, stays
    let index = json!({
        "schemaVersion": 2,
        "mediaType": media_type::DOCKER_MANIFEST_LIST,
        "annotations": {"org.example": "kept"},
        "manifests": [{
            "mediaType": media_type::DOCKER_MANIFEST,
            "digest": Digest::of(b"another tool's"),
            "size": 14,
            "platform": {"os": "linux", "architecture": "s390x", "os.version": "1"},
            "annotations": {"kept": "too"},
        }],
    });
    common::put(&*store, tag, index.to_string().as_bytes());
    registry
        .add_platform(layout, Local::Digest(&amd.digest), &reference)
        .unwrap();
    let now: Value = serde_json::from_slice(&get(&*store, tag)).unwrap();
    assert_eq!(now["annotations"]["org.example"], "kept");
    assert_eq!(now["mediaType"], media_type::OCI_INDEX);
    assert_eq!(now["manifests"][0]["digest"], amd.digest.to_string());
    assert_eq!(now["manifests"][1], index["manifests"][0]);

    // one platform is one platform however it is written: an image for
    // arm64 takes the place of the entry that says arm64 of v8, and of one
    // that says aarch64
    for (architecture, variant) in [("arm64", Some("v8")), ("aarch64", None)] {
        let mut platform = json!({"os": "linux", "architecture": architecture});
        if let Some(variant) = variant {
            platform["variant"] = variant.into();
        }
        let index = json!({
            "schemaVersion": 2,
            "mediaType": media_type::OCI_INDEX,
            "manifests": [{
                "mediaType": media_type::OCI_MANIFEST,
                "digest": Digest::of(b"an older build"),
                "size": 14,
                "platform": platform,
            }],
        });
        common::put(&*store, tag, index.to_string().as_bytes());
        registry
            .add_platform(layout, Local::Named("arm"), &reference)
            .unwrap();
        assert_eq!(
            listed(&*store, tag),
            [pair("linux/arm64", &arm)],
            "{architecture}"
        );
    }

    // what is not added
    let pinned = r(&format!("{APP}@{}", amd.digest));
    let error = registry
        .add_platform(layout, Local::Digest(&amd.digest), &pinned)
        .unwrap_err();
    assert_eq!(error.code(), "tag-required");
    let both = layout.add_index(&[arm.clone(), amd.clone()]).unwrap();
    let error = registry
        .add_platform(layout, Local::Digest(&both.digest), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "invalid-manifest");
    let error = registry
        .add_platform(layout, Local::Named("absent"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "not-found");
    let reading = Registry::reading(Box::new(store.clone()));
    let error = reading
        .add_platform(layout, Local::Named("arm"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "read-only");
}

#[test]
fn two_runners_that_add_their_platforms_at_once_are_both_listed() {
    let made = empty();
    let layout = &made.layout;
    let (arm, amd) = (small(layout, &arm64()), small(layout, &amd64()));
    let riscv = small(layout, &Platform::new("linux", "riscv64"));
    let reference = r("acme.com/tools/app:1.0");
    let tag = "v2/acme.com/tools/app/manifests/1.0";
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));

    // another runner adds its platform between this one's reading the tag
    // and writing it: once where there was no tag, and once where there was
    for (mine, theirs, count) in [(&arm, &amd, 2), (&riscv, &amd, 3)] {
        let mut raced = false;
        let (key, digest) = (tag.to_string(), theirs.digest.clone());
        let (their_layout, their_reference) = (layout.clone(), reference.clone());
        // the other runner writes to the same objects, past what watches
        let memory = store.inner.clone();
        *store.before.lock().unwrap() = Some(Box::new(move |_, written| {
            if written.as_str() == key && !std::mem::replace(&mut raced, true) {
                Registry::new(Box::new(memory.clone()))
                    .add_platform(&their_layout, Local::Digest(&digest), &their_reference)
                    .unwrap();
            }
        }));
        registry
            .add_platform(layout, Local::Digest(&mine.digest), &reference)
            .unwrap();
        let found = listed(&store.inner, tag);
        assert_eq!(found.len(), count, "{found:?}");
        for image in [mine, theirs] {
            assert!(
                found
                    .iter()
                    .any(|(_, digest)| *digest == image.digest.to_string())
            );
        }
    }
    assert_eq!(
        get(&store.inner, &tags_key(reference.name())),
        br#"{"name":"acme.com/tools/app","tags":["1.0"]}"#
    );

    // a runner that loses every time gives up, and says so: its image is
    // in the store under its digest, and the tag does not have it
    let newer = ImageBuilder::new(Platform::new("linux", "ppc64le"))
        .build(layout)
        .unwrap();
    let (key, mut count) = (tag.to_string(), 0u64);
    let (their_layout, memory) = (layout.clone(), store.inner.clone());
    *store.before.lock().unwrap() = Some(Box::new(move |_, written| {
        if written.as_str() == key {
            count += 1;
            let image = ImageBuilder::new(amd64())
                .created(count)
                .build(&their_layout)
                .unwrap();
            let reference = "acme.com/tools/app:1.0".parse().unwrap();
            Registry::new(Box::new(memory.clone()))
                .add_platform(&their_layout, Local::Digest(&image.digest), &reference)
                .unwrap();
        }
    }));
    let error = registry
        .add_platform(layout, Local::Digest(&newer.digest), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "conflict");
    *store.before.lock().unwrap() = None;
    assert!(
        registry
            .resolve(&r(&format!("{APP}@{}", newer.digest)))
            .is_ok()
    );
    let has = |digest: &Digest| {
        let found = listed(&store.inner, tag);
        found
            .iter()
            .any(|(_, listed)| *listed == digest.to_string())
    };
    assert!(!has(&newer.digest));
    // with nobody in the way, it is added
    registry
        .add_platform(layout, Local::Digest(&newer.digest), &reference)
        .unwrap();
    assert!(has(&newer.digest));
    assert_eq!(listed(&store.inner, tag).len(), 4);
}

/// The names of the files in a tar, with the size of each, in the order
/// they are in.
fn names(tar: &[u8]) -> Vec<(String, u64)> {
    let mut archive = tar::Archive::new(tar);
    let entries = archive.entries().unwrap();
    entries
        .map(|entry| {
            let entry = entry.unwrap();
            assert_eq!(entry.header().mtime().unwrap(), 0);
            assert_eq!(entry.header().uid().unwrap(), 0);
            (
                entry.path().unwrap().to_str().unwrap().to_string(),
                entry.size(),
            )
        })
        .collect()
}

/// A file of a tar, as JSON.
fn file_of(tar: &[u8], name: &str) -> Value {
    use std::io::Read;
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path().unwrap().to_str() == Some(name) {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            return serde_json::from_slice(&bytes).unwrap();
        }
    }
    panic!("the tar has no {name}")
}

#[test]
fn a_layout_is_written_as_a_tar_and_read_back() {
    let made = empty();
    let layout = &made.layout;
    let (arm, amd) = (small(layout, &arm64()), small(layout, &amd64()));
    let index = layout.add_index(&[arm.clone(), amd.clone()]).unwrap();
    layout.set_ref("acme.com/tools/app:1.0", &index).unwrap();
    layout.set_ref("arm", &arm).unwrap();
    // something else the layout has, which is no part of either
    let other = ImageBuilder::new(arm64())
        .layer(layer(layout, "other", b"other"))
        .build(layout)
        .unwrap();
    layout.set_ref("other", &other).unwrap();
    let save = |what: Option<Local<'_>>| {
        let mut tar = Vec::new();
        layout.save(what, &mut tar).unwrap();
        tar
    };

    // one image for one platform: what it needs, and nothing else
    let tar = save(Some(Local::Named("arm")));
    assert_eq!(tar, save(Some(Local::Named("arm"))));
    let files = names(&tar);
    let manifest = layout.document(&arm.digest).unwrap();
    let manifest = manifest.as_manifest().unwrap();
    let mut blobs: Vec<String> = [&arm.digest, &manifest.config.digest]
        .into_iter()
        .chain(manifest.layers.iter().map(|layer| &layer.digest))
        .map(|digest| format!("blobs/sha256/{}", digest.hex()))
        .collect();
    blobs.sort();
    let mut expected = vec!["blobs/".to_string(), "blobs/sha256/".to_string()];
    expected.extend(blobs.clone());
    expected.extend(["index.json", "manifest.json", "oci-layout"].map(str::to_string));
    assert_eq!(
        files
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        file_of(&tar, "oci-layout"),
        json!({"imageLayoutVersion": "1.0.0"})
    );
    // its index.json lists the image alone, under its name, with the name
    // that containerd and Docker load it as
    let mut entry = arm.clone();
    entry.annotations = [
        (
            "org.opencontainers.image.ref.name".to_string(),
            "arm".to_string(),
        ),
        (
            "io.containerd.image.name".to_string(),
            "arm:latest".to_string(),
        ),
    ]
    .into();
    assert_eq!(
        file_of(&tar, "index.json"),
        json!({"schemaVersion": 2, "mediaType": media_type::OCI_INDEX, "manifests": [entry]})
    );
    // and Docker's own list says where its configuration and its layers
    // are
    let blob = |digest: &Digest| format!("blobs/sha256/{}", digest.hex());
    let layers: Vec<String> = manifest
        .layers
        .iter()
        .map(|layer| blob(&layer.digest))
        .collect();
    assert_eq!(
        file_of(&tar, "manifest.json"),
        json!([{"Config": blob(&manifest.config.digest), "RepoTags": ["arm:latest"], "Layers": layers}])
    );

    // read back into a new layout, it is the image
    let loaded = Layout::load(&mut &tar[..], made.dir.path().join("loaded")).unwrap();
    assert_eq!(loaded.find("arm").unwrap().unwrap().digest, arm.digest);
    assert_eq!(loaded.index().unwrap().len(), 1);
    let mut found = common::blobs(&loaded);
    found.sort();
    let hexes: Vec<String> = blobs
        .iter()
        .map(|path| path["blobs/sha256/".len()..].to_string())
        .collect();
    assert_eq!(found, hexes);
    // and saved from there, it is the same tar
    let mut again = Vec::new();
    loaded.save(Some(Local::Named("arm")), &mut again).unwrap();
    assert_eq!(again, tar);

    // an index: every platform, a name as it was given, and no list of
    // Docker's own, which has no word for one
    let tar = save(Some(Local::Named("acme.com/tools/app:1.0")));
    let files = names(&tar);
    // 2 directories, the index, 2 manifests, 2 configurations, 3 layers,
    // index.json and oci-layout
    assert_eq!(files.len(), 2 + 8 + 2);
    assert!(!files.iter().any(|(name, _)| name == "manifest.json"));
    let listed = &file_of(&tar, "index.json")["manifests"][0];
    assert_eq!(listed["digest"], index.digest.to_string());
    assert_eq!(
        listed["annotations"]["io.containerd.image.name"],
        "acme.com/tools/app:1.0"
    );
    // loaded into the layout that has the other image, both are there
    let loaded = Layout::load(&mut &tar[..], made.dir.path().join("loaded")).unwrap();
    assert_eq!(
        loaded
            .find("acme.com/tools/app:1.0")
            .unwrap()
            .unwrap()
            .digest,
        index.digest
    );
    assert!(loaded.find("arm").unwrap().is_some());
    assert!(loaded.document(&amd.digest).is_ok());
    // for Docker's own loader, which loads one image for one platform and
    // wants its own list, an index is saved with that list for the platform
    // that is said: the tar is the same index, and one file more
    let mut for_docker = SaveOptions::default();
    for_docker.docker = Some(arm64());
    let docker = |options: &SaveOptions, what: Local<'_>| {
        let mut tar = Vec::new();
        layout
            .save_with(Some(what), options, &mut tar)
            .map(|()| tar)
    };
    let named = Local::Named("acme.com/tools/app:1.0");
    let with = docker(&for_docker, named).unwrap();
    assert_eq!(with, docker(&for_docker, named).unwrap());
    let mut expected = files.clone();
    expected.insert(expected.len() - 1, ("manifest.json".to_string(), 0));
    let found: Vec<String> = names(&with).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        found,
        expected
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
    );
    assert_eq!(file_of(&with, "index.json"), file_of(&tar, "index.json"));
    assert_eq!(
        file_of(&with, "manifest.json"),
        json!([{
            "Config": blob(&manifest.config.digest),
            "RepoTags": ["acme.com/tools/app:1.0"],
            "Layers": layers,
        }])
    );
    // the other platform, however it is written
    for_docker.docker = Some("linux/x86_64".parse().unwrap());
    let other = layout.document(&amd.digest).unwrap();
    let other = other.as_manifest().unwrap();
    let theirs = file_of(&docker(&for_docker, named).unwrap(), "manifest.json");
    assert_eq!(theirs[0]["Config"], blob(&other.config.digest));
    let their_layers: Vec<String> = other
        .layers
        .iter()
        .map(|layer| blob(&layer.digest))
        .collect();
    assert_eq!(theirs[0]["Layers"], json!(their_layers));
    assert_ne!(theirs[0]["Config"], blob(&manifest.config.digest));
    // a platform the index does not have
    for_docker.docker = Some(Platform::new("linux", "riscv64"));
    assert_eq!(
        docker(&for_docker, named).unwrap_err().code(),
        "no-matching-platform"
    );
    // of an image for one platform, the list is that image's whatever is
    // said
    assert_eq!(
        docker(&for_docker, Local::Named("arm")).unwrap(),
        save(Some(Local::Named("arm")))
    );

    // by its digest it has no name
    let tar = save(Some(Local::Digest(&arm.digest)));
    assert_eq!(file_of(&tar, "manifest.json")[0]["RepoTags"], json!([]));
    let unnamed = Layout::load(&mut &tar[..], made.dir.path().join("unnamed")).unwrap();
    assert_eq!(unnamed.index().unwrap()[0].digest, arm.digest);
    assert_eq!(unnamed.find("arm").unwrap(), None);

    // everything: every blob the layout has, and its index.json as it is
    let tar = save(None);
    assert_eq!(tar, save(None));
    let all = Layout::load(&mut &tar[..], made.dir.path().join("all")).unwrap();
    common::same_blobs(layout, &all);
    for name in ["arm", "other", "acme.com/tools/app:1.0"] {
        assert_eq!(
            all.find(name).unwrap(),
            layout.find(name).unwrap(),
            "{name}"
        );
    }
    assert_eq!(file_of(&tar, "manifest.json").as_array().unwrap().len(), 2);

    // what is not there, and what is not what it says
    let mut sink = Vec::new();
    assert_eq!(
        layout
            .save(Some(Local::Named("absent")), &mut sink)
            .unwrap_err()
            .code(),
        "not-found"
    );
    let path = layout.blob_path(&manifest.layers[0].digest);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"changed").unwrap();
    assert_eq!(
        layout
            .save(Some(Local::Named("arm")), &mut sink)
            .unwrap_err()
            .code(),
        "digest-mismatch"
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        layout
            .save(Some(Local::Named("arm")), &mut sink)
            .unwrap_err()
            .code(),
        "missing-content"
    );
    std::fs::write(&path, &bytes).unwrap();
}

#[test]
fn a_tar_that_is_not_a_layout_is_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let mut at = 0;
    let mut load = |files: &[(&str, &[u8])]| {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            // a name is set as it is, whatever it is
            let name = header.as_old_mut().name.as_mut();
            name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        at += 1;
        let into = dir.path().join(format!("loaded-{at}"));
        Layout::load(&mut &tar[..], &into).map(|layout| (layout, into))
    };
    let marker: (&str, &[u8]) = ("oci-layout", br#"{"imageLayoutVersion":"1.0.0"}"#);
    let empty: (&str, &[u8]) = ("index.json", br#"{"schemaVersion":2,"manifests":[]}"#);
    let blob = b"a blob";
    let name = format!("blobs/sha256/{}", Digest::of(blob).hex());
    let (layout, _) = load(&[marker, empty, (&name, blob)]).unwrap();
    assert_eq!(common::blobs(&layout).len(), 1);

    let code = |result: ooci::Result<(Layout, std::path::PathBuf)>| result.unwrap_err().code();
    assert_eq!(code(load(&[empty])), "invalid-layout");
    assert_eq!(code(load(&[marker])), "invalid-layout");
    assert_eq!(
        code(load(&[
            ("oci-layout", br#"{"imageLayoutVersion":"2.0.0"}"#),
            empty
        ])),
        "invalid-layout"
    );
    assert_eq!(
        code(load(&[marker, ("index.json", b"[]")])),
        "invalid-layout"
    );
    // a blob that is not what its name says
    assert_eq!(
        code(load(&[marker, empty, (&name, b"another")])),
        "digest-mismatch"
    );
    // an image that is listed and is not in the tar
    let listed = format!(
        r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"{}","digest":"{}","size":6}}]}}"#,
        media_type::OCI_MANIFEST,
        Digest::of(b"absent")
    );
    assert_eq!(
        code(load(&[marker, ("index.json", listed.as_bytes())])),
        "missing-content"
    );
    // what is not a tar
    let error = Layout::load(&mut &[b'x'; 1024][..], dir.path().join("junk")).unwrap_err();
    assert_eq!(error.code(), "invalid-layer");

    // no path of a tar is a path that is written to: what is named as
    // somewhere else is not a blob, and nothing is written there
    let (layout, into) = load(&[
        marker,
        empty,
        ("../outside", b"x"),
        ("/tmp/ooci-outside", b"x"),
        ("blobs/sha256/../../outside", b"x"),
        ("blobs/sha256/not-a-digest", b"x"),
        ("blobs/sha512/abc", b"x"),
    ])
    .unwrap();
    assert!(common::blobs(&layout).is_empty());
    assert!(!into.parent().unwrap().join("outside").exists());
    assert!(!into.join("outside").exists());
}

#[test]
fn a_blob_that_another_image_of_the_store_has_is_copied_and_not_sent() {
    let made = empty();
    let layout = &made.layout;
    let image = small(layout, &arm64());
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    registry
        .publish(
            layout,
            Local::Digest(&image.digest),
            &r("acme.com/tools/app:1.0"),
        )
        .unwrap();
    let blobs = |keys: &[String]| keys.iter().filter(|key| key.contains("/blobs/")).count();
    assert_eq!(blobs(&store.written()), 3);

    // under another name, the store has none of it: every blob is sent
    store.forget();
    registry
        .publish(
            layout,
            Local::Digest(&image.digest),
            &r("acme.com/tools/plain:1.0"),
        )
        .unwrap();
    assert_eq!(blobs(&store.written()), 3);
    assert!(store.copies.lock().unwrap().is_empty());

    // with the first image named as one to look in, each blob is copied
    // from it by the store, and none is sent
    store.forget();
    let mut options = PublishOptions::default();
    options.copy_from = vec![
        r("acme.com/tools/absent").name().clone(),
        r(APP).name().clone(),
    ];
    let other = r("acme.com/tools/other:1.0");
    registry
        .publish_with(layout, Local::Digest(&image.digest), &other, &options)
        .unwrap();
    assert_eq!(blobs(&store.written()), 0);
    // its manifest, its tag and its list of tags are its own
    assert_eq!(store.written().len(), 3);
    let copies = store.copies.lock().unwrap().clone();
    assert_eq!(copies.len(), 3);
    for (from, to) in &copies {
        assert!(
            from.starts_with("v2/acme.com/tools/app/blobs/sha256:"),
            "{from}"
        );
        assert_eq!(*to, from.replace("/app/", "/other/"));
        // a copy has what the blob had: its media type, and how long it
        // may be kept
        assert_eq!(get(&store.inner, to), get(&store.inner, from));
        assert_eq!(
            store.inner.cache_control(&common::k(to)),
            store.inner.cache_control(&common::k(from))
        );
    }
    // and it is the image, pulled from there
    let pulled = Layout::create(made.dir.path().join("pulled")).unwrap();
    registry.pull(&other, &Platforms::All, &pulled).unwrap();
    assert!(pulled.document(&image.digest).is_ok());

    // a new layer on top of what the other image has: the layer is sent,
    // and the rest is copied
    store.forget();
    store.copies.lock().unwrap().clear();
    let more = ImageBuilder::new(arm64())
        .base(&image.digest)
        .layer(layer(layout, "usr/bin/more", b"more"))
        .build(layout)
        .unwrap();
    let third = r("acme.com/tools/third:1.0");
    registry
        .publish_with(layout, Local::Digest(&more.digest), &third, &options)
        .unwrap();
    // the new layer and the new configuration
    assert_eq!(blobs(&store.written()), 2);
    assert_eq!(store.copies.lock().unwrap().len(), 2);

    // a platform that is added looks in the others as well
    store.forget();
    store.copies.lock().unwrap().clear();
    let fourth = r("acme.com/tools/fourth:1.0");
    registry
        .add_platform_with(layout, Local::Digest(&image.digest), &fourth, &options)
        .unwrap();
    assert_eq!(blobs(&store.written()), 0);
    assert_eq!(store.copies.lock().unwrap().len(), 3);
    // an image is not looked in for what it does not have itself
    options.copy_from = vec![fourth.name().clone()];
    store.forget();
    store.copies.lock().unwrap().clear();
    registry
        .publish_with(layout, Local::Digest(&image.digest), &fourth, &options)
        .unwrap();
    assert_eq!(blobs(&store.written()), 0);
    assert!(store.copies.lock().unwrap().is_empty());
}
