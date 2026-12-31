//! Manifests and indexes, and what is read out of them.

use ooci::{Body, Digest, Document, Platform, Platforms, media_type};

const HEX: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

fn descriptor(kind: &str) -> String {
    format!(r#"{{"mediaType":"{kind}","digest":"sha256:{HEX}","size":4}}"#)
}

fn code(text: &str) -> &'static str {
    match Document::parse(text.as_bytes().to_vec()) {
        Ok(_) => "ok",
        Err(error) => error.code(),
    }
}

#[test]
fn a_manifest_and_an_index_are_read_of_each_kind() {
    let config = descriptor("application/vnd.oci.image.config.v1+json");
    let layer = descriptor("application/vnd.oci.image.layer.v1.tar+gzip");
    for kind in [media_type::OCI_MANIFEST, media_type::DOCKER_MANIFEST] {
        let text = format!(
            r#"{{"schemaVersion":2,"mediaType":"{kind}","config":{config},"layers":[{layer},{layer}],"annotations":null,"subject":{config},"artifactType":"application/x"}}"#
        );
        let document = Document::parse(text.as_bytes().to_vec()).unwrap();
        assert_eq!(document.media_type(), kind);
        assert_eq!(document.digest(), &Digest::of(text.as_bytes()));
        assert_eq!(document.descriptor().size, text.len() as u64);
        assert_eq!(document.bytes(), text.as_bytes());
        let manifest = document.as_manifest().unwrap();
        assert!(document.as_index().is_none());
        assert_eq!(manifest.layers.len(), 2);
        assert_eq!(manifest.config.size, 4);
        assert_eq!(manifest.config.digest.hex(), HEX);
        assert!(manifest.subject.is_some());
        assert_eq!(manifest.artifact_type.as_deref(), Some("application/x"));
    }
    for kind in [media_type::OCI_INDEX, media_type::DOCKER_MANIFEST_LIST] {
        let text = format!(
            r#"{{"schemaVersion":2,"mediaType":"{kind}","manifests":[{{"mediaType":"{}","digest":"sha256:{HEX}","size":4,"platform":{{"architecture":"arm64","os":"linux","variant":"v8","os.version":"1","features":["x"]}},"annotations":{{"a":"b"}}}}]}}"#,
            media_type::OCI_MANIFEST
        );
        let document = Document::parse(text.as_bytes().to_vec()).unwrap();
        let Body::Index(index) = document.body() else {
            panic!("{kind} is an index")
        };
        let platform = index.manifests[0].platform.clone().unwrap();
        assert_eq!(platform.to_string(), "linux/arm64/v8");
        assert_eq!(platform.os_version.as_deref(), Some("1"));
        assert_eq!(index.manifests[0].annotations["a"], "b");
    }
}

#[test]
fn what_is_not_a_manifest_or_an_index_is_refused_with_its_code() {
    let config = descriptor("application/vnd.oci.image.config.v1+json");
    let oci = media_type::OCI_MANIFEST;
    let index = media_type::OCI_INDEX;
    let manifest = |version: &str, kind: &str, config: &str, more: &str| {
        format!(
            r#"{{"schemaVersion":{version},"mediaType":"{kind}","config":{config},"layers":[]{more}}}"#
        )
    };
    let bad = "invalid-manifest";
    assert_eq!(code(&manifest("2", oci, &config, "")), "ok");
    assert_eq!(
        code(&manifest("2", oci, &config, r#","nobody-knows":{"a":1}"#)),
        "ok"
    );
    for (text, expect) in [
        (manifest("1", oci, &config, ""), bad),
        (manifest("\"2\"", oci, &config, ""), bad),
        (
            manifest("2", "application/vnd.oci.image.config.v1+json", &config, ""),
            "unsupported-media-type",
        ),
        (
            manifest(
                "2",
                "application/vnd.docker.distribution.manifest.v1+json",
                &config,
                "",
            ),
            "unsupported-media-type",
        ),
        (manifest("2", "", &config, ""), "unsupported-media-type"),
        // no schemaVersion, no mediaType, no config, no layers
        (
            format!(r#"{{"mediaType":"{oci}","config":{config},"layers":[]}}"#),
            bad,
        ),
        (
            format!(r#"{{"schemaVersion":2,"config":{config},"layers":[]}}"#),
            bad,
        ),
        (
            format!(r#"{{"schemaVersion":2,"mediaType":"{oci}","layers":[]}}"#),
            bad,
        ),
        (
            format!(r#"{{"schemaVersion":2,"mediaType":"{oci}","config":{config}}}"#),
            bad,
        ),
        (
            format!(r#"{{"schemaVersion":2,"mediaType":"{index}"}}"#),
            bad,
        ),
        // what belongs to the other kind
        (manifest("2", oci, &config, r#","manifests":[]"#), bad),
        (manifest("2", index, &config, r#","manifests":[]"#), bad),
        (
            format!(r#"{{"schemaVersion":2,"mediaType":"{index}","manifests":[],"layers":[]}}"#),
            bad,
        ),
        // a digest that is not one, or of another algorithm, and a size
        // that is not there or is not one
        (
            manifest(
                "2",
                oci,
                r#"{"mediaType":"a/b","digest":"sha256:abc","size":4}"#,
                "",
            ),
            bad,
        ),
        (
            manifest(
                "2",
                oci,
                &format!(r#"{{"mediaType":"a/b","digest":"sha512:{HEX}{HEX}","size":4}}"#),
                "",
            ),
            bad,
        ),
        (
            manifest(
                "2",
                oci,
                &format!(r#"{{"mediaType":"a/b","digest":"sha256:{HEX}"}}"#),
                "",
            ),
            bad,
        ),
        (
            manifest(
                "2",
                oci,
                &format!(r#"{{"mediaType":"a/b","digest":"sha256:{HEX}","size":-1}}"#),
                "",
            ),
            bad,
        ),
        (
            manifest(
                "2",
                oci,
                &format!(r#"{{"mediaType":"a/b","digest":"sha256:{HEX}","size":"4"}}"#),
                "",
            ),
            bad,
        ),
        (
            manifest(
                "2",
                oci,
                &format!(r#"{{"digest":"sha256:{HEX}","size":4}}"#),
                "",
            ),
            bad,
        ),
        // a field that is written twice
        (manifest("2", oci, &config, r#","schemaVersion":2"#), bad),
        (
            manifest("2", oci, &config, &format!(r#","config":{config}"#)),
            bad,
        ),
        // what is written as an array and not as an object
        (format!(r#"[2,"{oci}",{config},[]]"#), bad),
        (
            manifest("2", oci, &format!(r#"["a/b","sha256:{HEX}",4]"#), ""),
            bad,
        ),
        (
            format!(
                r#"{{"schemaVersion":2,"mediaType":"{index}","manifests":[["{oci}","sha256:{HEX}",4]]}}"#
            ),
            bad,
        ),
        (
            format!(
                r#"{{"schemaVersion":2,"mediaType":"{index}","manifests":[{{"mediaType":"{oci}","digest":"sha256:{HEX}","size":4,"platform":["linux","arm64"]}}]}}"#
            ),
            bad,
        ),
        ("".to_string(), bad),
        ("null".to_string(), bad),
        ("{}".to_string(), bad),
        (format!("{} trailing", manifest("2", oci, &config, "")), bad),
        (
            format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)),
            bad,
        ),
        (" ".repeat(4 * 1024 * 1024 + 1), "too-large"),
    ] {
        let shown: String = text.chars().take(200).collect();
        assert_eq!(code(&text), expect, "{shown}");
    }
}

#[test]
fn a_platform_is_written_and_matched() {
    let p = |text: &str| text.parse::<Platform>().unwrap();
    assert_eq!(p("linux/arm64"), Platform::new("linux", "arm64"));
    assert_eq!(
        p("linux/arm/v7"),
        Platform::new("linux", "arm").variant("v7")
    );
    for text in ["linux/arm64", "linux/arm/v7", "windows/amd64"] {
        assert_eq!(p(text).to_string(), text);
    }
    for text in [
        "",
        "linux",
        "linux/",
        "/arm64",
        "linux/arm64/v8/x",
        "linux/arm 64",
        "linux//v8",
    ] {
        let error = text.parse::<Platform>().unwrap_err();
        assert_eq!(error.code(), "invalid-platform", "{text:?}");
    }
    // one with no variant is any variant, and one with a variant is that one
    assert!(p("linux/arm64").matches(&p("linux/arm64/v8")));
    assert!(p("linux/arm64").matches(&p("linux/arm64")));
    assert!(p("linux/arm/v7").matches(&p("linux/arm/v7")));
    assert!(!p("linux/arm/v7").matches(&p("linux/arm/v6")));
    // arm with no variant is v7, and arm64 of v8 is arm64
    assert!(p("linux/arm/v7").matches(&p("linux/arm")));
    assert!(!p("linux/arm/v6").matches(&p("linux/arm")));
    assert!(p("linux/arm64/v8").matches(&p("linux/arm64")));
    assert!(p("linux/aarch64").same(&p("linux/arm64/v8")));
    assert!(!p("linux/arm64").same(&p("linux/arm64/v9")));
    assert_eq!(p("Linux/x86_64").to_string(), "linux/amd64");
    // what is made and not read is as it was made, until it is compared
    let written = Platform::new("linux", "aarch64").variant("v8");
    assert_eq!(written.to_string(), "linux/aarch64/v8");
    assert_eq!(written.normalized(), p("linux/arm64"));
    assert!(written.same(&Platform::new("linux", "arm64")));
    assert!(!p("linux/arm64").matches(&p("linux/amd64")));
    assert!(!p("linux/arm64").matches(&p("darwin/arm64")));
    assert_ne!(Platforms::All, Platforms::Only(vec![]));
}
