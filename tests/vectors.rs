//! Which text is a name, a reference and a digest, and which key each
//! object of an image is under.
//!
//! The cases are test vectors: the files of `testdata/vectors` are written
//! from them, and another implementation is held to the same files.
//!
//!     cargo test --test vectors -- --ignored regenerate_vectors

use ooci::{Digest, Name, Pointer, Reference, Tag, blob_key, manifest_key, tags_key};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::PathBuf;

fn path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/vectors")
        .join(file)
}

/// The file as it is written: a case to a line, so that a changed case is a
/// changed line.
fn written<C: Serialize>(cases: &[C]) -> String {
    let lines: Vec<String> = cases
        .iter()
        .map(|case| serde_json::to_string(case).unwrap())
        .collect();
    format!("[\n{}\n]\n", lines.join(",\n"))
}

/// That no two of `names` are one.
fn unique(mut names: Vec<&str>) {
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "two cases have one name");
}

/// The committed vectors are the ones the cases generate.
fn on_disk<C: Serialize + DeserializeOwned + PartialEq>(file: &str, cases: &[C], run: fn(&[C])) {
    let path = path(file);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}; run regenerate_vectors", path.display()));
    let on_disk: Vec<C> = serde_json::from_str(&text).unwrap();
    run(&on_disk);
    assert!(
        on_disk == cases && text == written(cases),
        "{} is not what the cases generate: run regenerate_vectors",
        path.display()
    );
}

fn regenerate<C: Serialize>(file: &str, cases: &[C]) {
    std::fs::create_dir_all(path(file).parent().unwrap()).unwrap();
    std::fs::write(path(file), written(cases)).unwrap();
}

/// The three tests of a file of vectors: the cases that are built here,
/// the file that is committed, and writing the file again.
macro_rules! vectors {
    ($file:literal) => {
        #[test]
        fn cases_built_in_code() {
            run(&cases());
        }

        /// The committed vectors are the ones the cases generate.
        #[test]
        fn vectors_on_disk() {
            super::on_disk($file, &cases(), run);
        }

        #[test]
        #[ignore = "rewrites the vectors"]
        fn regenerate_vectors() {
            super::regenerate($file, &cases());
        }
    };
}

const HEX: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

mod names {
    use super::*;

    /// A case: `text`, and whether it is the name of an image.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        text: String,
        /// `ok`, or the code of the error.
        expect: String,
    }

    /// The cases, with what is expected of each written out by hand.
    fn cases() -> Vec<Case> {
        let case = |name: &str, text: &str, expect: &str| Case {
            name: name.to_string(),
            text: text.to_string(),
            expect: expect.to_string(),
        };
        let (ok, bad) = ("ok", "invalid-name");
        let label = "a".repeat(63);
        // 253 bytes of publisher: three labels of 63 and one of 61
        let publisher = format!("{label}.{label}.{label}.{}", "a".repeat(61));
        vec![
            // publisher/repo/image, the publisher a domain
            case("three-parts", "acme.com/tools/app", ok),
            case("a-publisher-of-one-label", "localhost/tools/app", ok),
            case("digits", "0.example/1/2", ok),
            case("a-hyphen-in-a-label", "my-org.example/tools/app", ok),
            case("hyphens-in-a-label", "xn--bcher-kva.example/tools/app", ok),
            case("a-dot-in-a-part", "acme.com/tools.v2/app.server", ok),
            case("an-underscore-in-a-part", "acme.com/dev_tools/my_app", ok),
            case(
                "two-underscores-in-a-part",
                "acme.com/dev__tools/my__app",
                ok,
            ),
            case("hyphens-in-a-part", "acme.com/dev-tools/my---app", ok),
            case("a-label-of-63", &format!("{label}.com/tools/app"), ok),
            // a name is 255 bytes at most, and its publisher 253: so the
            // longest publisher a name can have is 251
            case("255-bytes", &format!("{}/a/b", &publisher[2..]), ok),
            case("256-bytes", &format!("{}/a/b", &publisher[1..]), bad),
            case("a-publisher-of-253", &format!("{publisher}/a/b"), bad),
            case("empty", "", bad),
            case("one-part", "app", bad),
            case("two-parts", "acme.com/app", bad),
            case("four-parts", "acme.com/tools/sub/app", bad),
            case("an-empty-publisher", "/tools/app", bad),
            case("an-empty-repo", "acme.com//app", bad),
            case("an-empty-image", "acme.com/tools/", bad),
            case("an-upper-case-publisher", "Acme.com/tools/app", bad),
            case("an-upper-case-repo", "acme.com/Tools/app", bad),
            case("an-upper-case-image", "acme.com/tools/App", bad),
            case(
                "a-publisher-that-ends-with-a-dot",
                "acme.com./tools/app",
                bad,
            ),
            case(
                "a-publisher-that-begins-with-a-dot",
                ".acme.com/tools/app",
                bad,
            ),
            case(
                "a-publisher-with-an-empty-label",
                "acme..com/tools/app",
                bad,
            ),
            case(
                "a-publisher-with-an-underscore",
                "my_org.example/tools/app",
                bad,
            ),
            case(
                "a-label-that-begins-with-a-hyphen",
                "-acme.com/tools/app",
                bad,
            ),
            case(
                "a-label-that-ends-with-a-hyphen",
                "acme-.com/tools/app",
                bad,
            ),
            case("a-label-of-64", &format!("{label}a.com/tools/app"), bad),
            case("a-publisher-with-a-port", "acme.com:5000/tools/app", bad),
            case("not-ascii", "b\u{fc}cher.example/tools/app", bad),
            case("a-part-that-begins-with-a-dot", "acme.com/.tools/app", bad),
            case("a-part-that-ends-with-a-hyphen", "acme.com/tools/app-", bad),
            case(
                "a-part-that-begins-with-an-underscore",
                "acme.com/_tools/app",
                bad,
            ),
            case("two-dots-in-a-part", "acme.com/tools/my..app", bad),
            case(
                "three-underscores-in-a-part",
                "acme.com/tools/my___app",
                bad,
            ),
            case(
                "a-dot-and-a-hyphen-in-a-part",
                "acme.com/tools/my.-app",
                bad,
            ),
            case("a-part-that-is-two-dots", "acme.com/../app", bad),
            case("a-space", "acme.com/tools/my app", bad),
            case("a-tag", "acme.com/tools/app:1.0", bad),
            case("a-digest", &format!("acme.com/tools/app@sha256:{HEX}"), bad),
            case("a-backslash", "acme.com\\tools\\app", bad),
            case("a-nul", "acme.com/tools/app\0", bad),
            case("a-scheme", "https://acme.com/tools/app", bad),
        ]
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            match Name::new(&case.text) {
                // what is taken is kept as it was given
                Ok(name) => {
                    assert_eq!(case.expect, "ok", "{}", case.name);
                    assert_eq!(name.to_string(), case.text, "{}", case.name);
                    let parts = [name.publisher(), name.repo(), name.image()].join("/");
                    assert_eq!(parts, case.text, "{}", case.name);
                }
                Err(error) => assert_eq!(case.expect, error.code(), "{}", case.name),
            }
        }
    }

    vectors!("names.json");
}

mod references {
    use super::*;

    /// A case: `text`, and whether it is a reference. One that is has the
    /// `image` it is of, its `tag` or its `digest`, and what it is
    /// `written` back as.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        text: String,
        /// `ok`, or the code of the error.
        expect: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        written: Option<String>,
    }

    /// The cases, with what is expected of each written out by hand.
    fn cases() -> Vec<Case> {
        let app = "acme.com/tools/app";
        let tagged = |name: &str, text: &str, tag: &str, written: &str| Case {
            name: name.to_string(),
            text: text.to_string(),
            expect: "ok".to_string(),
            image: Some(app.to_string()),
            tag: Some(tag.to_string()),
            digest: None,
            written: Some(written.to_string()),
        };
        let bad = |name: &str, text: &str, expect: &str| Case {
            name: name.to_string(),
            text: text.to_string(),
            expect: expect.to_string(),
            ..Case::default()
        };
        let pinned = format!("{app}@sha256:{HEX}");
        let long = "a".repeat(128);
        vec![
            tagged(
                "a-tag",
                "acme.com/tools/app:1.2.0",
                "1.2.0",
                "acme.com/tools/app:1.2.0",
            ),
            // a name alone is the tag latest, and is written back with it
            tagged("a-name-alone", app, "latest", "acme.com/tools/app:latest"),
            tagged(
                "upper-case-in-a-tag",
                "acme.com/tools/app:RC_1",
                "RC_1",
                "acme.com/tools/app:RC_1",
            ),
            tagged(
                "a-tag-that-begins-with-an-underscore",
                "acme.com/tools/app:_x",
                "_x",
                "acme.com/tools/app:_x",
            ),
            tagged(
                "dots-and-hyphens-in-a-tag",
                "acme.com/tools/app:1.0--rc..1",
                "1.0--rc..1",
                "acme.com/tools/app:1.0--rc..1",
            ),
            tagged(
                "a-tag-of-128",
                &format!("{app}:{long}"),
                &long,
                &format!("{app}:{long}"),
            ),
            // sha256- and what is not 64 lower case digits is a tag as any other
            tagged(
                "a-tag-that-begins-as-a-reserved-one",
                "acme.com/tools/app:sha256-abc",
                "sha256-abc",
                "acme.com/tools/app:sha256-abc",
            ),
            // a digest and then what is not a dot is a tag as any other
            tagged(
                "a-digest-and-more-in-a-tag",
                &format!("{app}:sha256-{HEX}-sig"),
                &format!("sha256-{HEX}-sig"),
                &format!("{app}:sha256-{HEX}-sig"),
            ),
            tagged(
                "a-digest-and-more-digits-in-a-tag",
                &format!("{app}:sha256-{HEX}0"),
                &format!("sha256-{HEX}0"),
                &format!("{app}:sha256-{HEX}0"),
            ),
            Case {
                name: "a-digest".to_string(),
                text: pinned.clone(),
                expect: "ok".to_string(),
                image: Some(app.to_string()),
                tag: None,
                digest: Some(format!("sha256:{HEX}")),
                written: Some(pinned.clone()),
            },
            bad("empty", "", "invalid-name"),
            bad("a-name-that-is-not-one", "acme.com/app:1.0", "invalid-name"),
            bad(
                "a-name-that-is-not-one-and-a-digest",
                &format!("app@sha256:{HEX}"),
                "invalid-name",
            ),
            // a tag and a digest together are not taken
            bad(
                "a-tag-and-a-digest",
                &format!("{app}:1.0@sha256:{HEX}"),
                "invalid-name",
            ),
            bad("a-port", "acme.com:5000/tools/app", "invalid-name"),
            bad("an-empty-tag", "acme.com/tools/app:", "invalid-tag"),
            bad(
                "a-tag-that-begins-with-a-dot",
                "acme.com/tools/app:.1",
                "invalid-tag",
            ),
            bad(
                "a-tag-that-begins-with-a-hyphen",
                "acme.com/tools/app:-1",
                "invalid-tag",
            ),
            bad("a-tag-of-129", &format!("{app}:{long}a"), "invalid-tag"),
            bad("a-space-in-a-tag", "acme.com/tools/app:1 0", "invalid-tag"),
            bad(
                "a-plus-in-a-tag",
                "acme.com/tools/app:1.0+build",
                "invalid-tag",
            ),
            bad("two-colons", "acme.com/tools/app:1:0", "invalid-tag"),
            bad("a-slash-in-a-tag", "acme.com/tools/app:a/b", "invalid-tag"),
            // kept for what refers to an image
            bad(
                "a-reserved-tag",
                &format!("{app}:sha256-{HEX}"),
                "reserved-tag",
            ),
            // and so is one with a dot and anything after the digest, which
            // is how other tools tag a signature and the like
            bad(
                "a-reserved-tag-with-a-suffix",
                &format!("{app}:sha256-{HEX}.sig"),
                "reserved-tag",
            ),
            bad(
                "a-reserved-tag-with-a-dot",
                &format!("{app}:sha256-{HEX}."),
                "reserved-tag",
            ),
            bad(
                "a-reserved-tag-with-a-longer-suffix",
                &format!("{app}:sha256-{HEX}.att.v2-x"),
                "reserved-tag",
            ),
            bad("an-empty-digest", "acme.com/tools/app@", "invalid-digest"),
            bad(
                "a-short-digest",
                "acme.com/tools/app@sha256:9f86d0",
                "invalid-digest",
            ),
            bad(
                "an-upper-case-digest",
                &format!("{app}@sha256:{}", HEX.to_uppercase()),
                "invalid-digest",
            ),
            bad(
                "a-digest-with-no-algorithm",
                &format!("{app}@{HEX}"),
                "invalid-digest",
            ),
            bad(
                "two-digests",
                &format!("{pinned}@sha256:{HEX}"),
                "invalid-digest",
            ),
            bad(
                "a-digest-of-another-algorithm",
                &format!("{app}@sha512:{HEX}{HEX}"),
                "unsupported-digest",
            ),
        ]
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            match Reference::new(&case.text) {
                Ok(reference) => {
                    assert_eq!(case.expect, "ok", "{}", case.name);
                    let name = &case.name;
                    assert_eq!(Some(reference.name().to_string()), case.image, "{name}");
                    assert_eq!(reference.tag().map(Tag::to_string), case.tag, "{name}");
                    assert_eq!(
                        reference.digest().map(Digest::to_string),
                        case.digest,
                        "{name}"
                    );
                    assert_eq!(Some(reference.to_string()), case.written, "{name}");
                    // what is written back is read as the same reference
                    let again: Reference = reference.to_string().parse().unwrap();
                    assert_eq!(again, reference, "{name}");
                }
                Err(error) => {
                    assert_eq!(case.expect, error.code(), "{}", case.name);
                    let said = (&case.image, &case.tag, &case.digest, &case.written);
                    assert_eq!(said, (&None, &None, &None, &None), "{}", case.name);
                }
            }
        }
    }

    vectors!("references.json");
}

mod digests {
    use super::*;

    /// A case of one of two kinds. `parse`: `text`, and whether it is a
    /// digest. `of`: `text`, and the `digest` of its bytes as UTF-8.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        kind: String,
        text: String,
        /// `ok`, or the code of the error.
        expect: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
    }

    /// The cases, with what is expected of each written out by hand: the
    /// digests are the ones every tool gives for these bytes.
    fn cases() -> Vec<Case> {
        let parse = |name: &str, text: &str, expect: &str| Case {
            name: format!("parse-{name}"),
            kind: "parse".to_string(),
            text: text.to_string(),
            expect: expect.to_string(),
            digest: None,
        };
        let of = |name: &str, text: &str, digest: &str| Case {
            name: format!("of-{name}"),
            kind: "of".to_string(),
            text: text.to_string(),
            expect: "ok".to_string(),
            digest: Some(digest.to_string()),
        };
        let (ok, bad, other) = ("ok", "invalid-digest", "unsupported-digest");
        vec![
            parse("sha256", &format!("sha256:{HEX}"), ok),
            parse("zeros", &format!("sha256:{}", "0".repeat(64)), ok),
            parse("empty", "", bad),
            parse("the-digits-alone", HEX, bad),
            parse("no-digits", "sha256:", bad),
            parse("63-digits", &format!("sha256:{}", &HEX[1..]), bad),
            parse("65-digits", &format!("sha256:{HEX}0"), bad),
            parse(
                "upper-case-digits",
                &format!("sha256:{}", HEX.to_uppercase()),
                bad,
            ),
            parse("an-upper-case-algorithm", &format!("SHA256:{HEX}"), bad),
            parse(
                "what-is-not-a-digit",
                &format!("sha256:{}g", &HEX[1..]),
                bad,
            ),
            parse("a-space-before", &format!(" sha256:{HEX}"), bad),
            parse("a-newline-after", &format!("sha256:{HEX}\n"), bad),
            parse("a-hyphen-for-the-colon", &format!("sha256-{HEX}"), bad),
            parse("a-slash", &format!("sha256:{}/../x", &HEX[5..]), bad),
            parse("sha512", &format!("sha512:{HEX}{HEX}"), other),
            parse("sha384", &format!("sha384:{HEX}{}", &HEX[..32]), other),
            parse(
                "an-algorithm-of-two-parts",
                "sha256+b64u:LCa0a2j_xo_5m0U8HTBBNBNCLXBkg7-g-YpeiGJm564",
                other,
            ),
            parse("blake3", &format!("blake3:{HEX}"), other),
            parse("an-algorithm-with-nothing-after-it", "sha512:", bad),
            parse(
                "an-algorithm-that-ends-with-a-plus",
                &format!("sha256+:{HEX}"),
                bad,
            ),
            of(
                "nothing",
                "",
                "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            of(
                "abc",
                "abc",
                "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            of("test", "test", &format!("sha256:{HEX}")),
            of(
                "an-empty-object",
                "{}",
                "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
            ),
        ]
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            let name = &case.name;
            match case.kind.as_str() {
                "parse" => match Digest::new(&case.text) {
                    Ok(digest) => {
                        assert_eq!(case.expect, "ok", "{name}");
                        assert_eq!(digest.to_string(), case.text, "{name}");
                        assert_eq!(format!("sha256:{}", digest.hex()), case.text, "{name}");
                    }
                    Err(error) => assert_eq!(case.expect, error.code(), "{name}"),
                },
                "of" => {
                    let digest = Digest::of(case.text.as_bytes());
                    assert_eq!(Some(digest.to_string()), case.digest, "{name}");
                    // in pieces it is the same
                    let mut hasher = ooci::Hasher::new();
                    for byte in case.text.as_bytes() {
                        hasher.update(&[*byte]);
                    }
                    assert_eq!(hasher.finish(), digest, "{name}");
                }
                other => panic!("{name}: {other:?} is no kind of case"),
            }
        }
    }

    vectors!("digests.json");
}

mod keys {
    use super::*;

    /// A case: the `key` of an object of the `image`. A `manifest` is under
    /// its `tag` or its `digest`, a `blob` under its `digest`, and `tags`
    /// is the list of the image's tags. `referrers` is the list of what
    /// refers to the manifest or the index `digest`, and `referrers-tag`
    /// the same list under a tag. `ping` is the object that answers
    /// `/v2/`, which is of no image.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
        key: String,
        expect: String,
    }

    /// The cases, with the key of each written out by hand.
    fn cases() -> Vec<Case> {
        let case = |name: &str, kind: &str, image: &str, tag: &str, digest: &str, key: &str| {
            let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
            Case {
                name: name.to_string(),
                kind: kind.to_string(),
                image: some(image),
                tag: some(tag),
                digest: some(digest),
                key: key.to_string(),
                expect: "ok".to_string(),
            }
        };
        let digest = format!("sha256:{HEX}");
        vec![
            case(
                "a-tag",
                "manifest",
                "acme.com/tools/app",
                "1.2.0",
                "",
                "v2/acme.com/tools/app/manifests/1.2.0",
            ),
            case(
                "the-tag-latest",
                "manifest",
                "acme.com/tools/app",
                "latest",
                "",
                "v2/acme.com/tools/app/manifests/latest",
            ),
            case(
                "an-upper-case-tag",
                "manifest",
                "my-org.example/dev_tools/my.app",
                "RC_1",
                "",
                "v2/my-org.example/dev_tools/my.app/manifests/RC_1",
            ),
            // the colon of a digest is kept in the key
            case(
                "a-manifest-by-its-digest",
                "manifest",
                "acme.com/tools/app",
                "",
                &digest,
                &format!("v2/acme.com/tools/app/manifests/sha256:{HEX}"),
            ),
            case(
                "a-blob",
                "blob",
                "acme.com/tools/app",
                "",
                &digest,
                &format!("v2/acme.com/tools/app/blobs/sha256:{HEX}"),
            ),
            case(
                "a-blob-of-another-image",
                "blob",
                "acme.com/tools/other",
                "",
                &digest,
                &format!("v2/acme.com/tools/other/blobs/sha256:{HEX}"),
            ),
            case(
                "the-list-of-tags",
                "tags",
                "acme.com/tools/app",
                "",
                "",
                "v2/acme.com/tools/app/tags/list",
            ),
            // what refers to a manifest or an index, and the same under
            // the tag that clients fall back to, which has a hyphen where
            // a digest has a colon
            case(
                "what-refers-to-an-image",
                "referrers",
                "acme.com/tools/app",
                "",
                &digest,
                &format!("v2/acme.com/tools/app/referrers/sha256:{HEX}"),
            ),
            case(
                "what-refers-to-an-image-under-a-tag",
                "referrers-tag",
                "acme.com/tools/app",
                "",
                &digest,
                &format!("v2/acme.com/tools/app/manifests/sha256-{HEX}"),
            ),
            // it ends with a slash: it is what answers /v2/, and is under
            // the root of the store as every other key is
            case("the-ping", "ping", "", "", "", "v2/"),
        ]
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            let name = || Name::new(case.image.as_deref().unwrap()).unwrap();
            let digest = || Digest::new(case.digest.as_deref().unwrap()).unwrap();
            let key = match case.kind.as_str() {
                "manifest" => match &case.tag {
                    Some(tag) => manifest_key(&name(), &Pointer::Tag(Tag::new(tag).unwrap())),
                    None => manifest_key(&name(), &Pointer::Digest(digest())),
                },
                "blob" => blob_key(&name(), &digest()),
                "tags" => tags_key(&name()),
                "referrers" => ooci::referrers_key(&name(), &digest()),
                "referrers-tag" => ooci::referrers_tag_key(&name(), &digest()),
                "ping" => ooci::PING_KEY.to_string(),
                other => panic!("{}: {other:?} is no kind of case", case.name),
            };
            assert_eq!(key, case.key, "{}", case.name);
            // a key that ends with a slash is one a store takes only as
            // the key of an object that is named as a folder
            let taken = match case.kind.as_str() {
                "ping" => ooci::ostore::ObjectKey::folder(key.as_str()),
                _ => ooci::ostore::ObjectKey::new(key.as_str()),
            };
            assert_eq!(taken.unwrap().as_str(), case.key, "{}", case.name);
            assert_eq!(case.expect, "ok", "{}", case.name);
        }
    }

    vectors!("keys.json");
}

mod layers {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ooci::{Entry, write_layer};

    /// One thing in a layer. `kind` is `directory`, `file`, `symlink` or
    /// `hard-link`. A file has its contents as `contents_b64`, and is said
    /// to be `size` bytes where that is not how many they are. A link has
    /// its `target`. `mode` is a number, as are `uid` and `gid`, and
    /// `mtime` is there where the entry has a time of its own.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Thing {
        path: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtime: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contents_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    }

    /// A case: the `entries` of a layer whose time is `mtime`, in the order
    /// they are given in, and what the layer is: the `diff_id`, which is
    /// the SHA-256 of the tar, and how many bytes the tar is. Or the code
    /// of the error, where it is no layer.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        mtime: u64,
        entries: Vec<Thing>,
        /// `ok`, or the code of the error.
        expect: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tar_size: Option<u64>,
    }

    fn thing(kind: &str, path: &str) -> Thing {
        Thing {
            path: path.to_string(),
            kind: kind.to_string(),
            ..Thing::default()
        }
    }

    fn dir(path: &str, mode: u32) -> Thing {
        Thing {
            mode: Some(mode),
            ..thing("directory", path)
        }
    }

    fn file(path: &str, mode: u32, contents: &[u8]) -> Thing {
        Thing {
            mode: Some(mode),
            contents_b64: Some(STANDARD.encode(contents)),
            ..thing("file", path)
        }
    }

    fn link(kind: &str, path: &str, target: &str) -> Thing {
        Thing {
            target: Some(target.to_string()),
            ..thing(kind, path)
        }
    }

    fn owned(mut thing: Thing, uid: u32, gid: u32) -> Thing {
        (thing.uid, thing.gid) = (Some(uid), Some(gid));
        thing
    }

    /// What `entries` are as a layer: the digest of the tar and its size,
    /// or the code of the error.
    fn made(entries: &[Thing], mtime: u64) -> Result<(String, u64), String> {
        let contents: Vec<Vec<u8>> = entries
            .iter()
            .map(|thing| {
                STANDARD
                    .decode(thing.contents_b64.as_deref().unwrap_or(""))
                    .unwrap()
            })
            .collect();
        let mut given = Vec::new();
        for (thing, contents) in entries.iter().zip(&contents) {
            let mode = thing.mode.unwrap_or(0);
            let target = thing.target.clone().unwrap_or_default();
            let mut entry = match thing.kind.as_str() {
                "directory" => Entry::directory(&thing.path, mode),
                "file" => {
                    let size = thing.size.unwrap_or(contents.len() as u64);
                    Entry::file(&thing.path, mode, size, &contents[..])
                }
                "symlink" => Entry::symlink(&thing.path, target),
                "hard-link" => Entry::hard_link(&thing.path, target),
                "whiteout" => Entry::whiteout(&thing.path),
                "opaque" => Entry::opaque(&thing.path),
                other => panic!("{other:?} is no kind of entry"),
            };
            if thing.uid.is_some() || thing.gid.is_some() {
                entry = entry.owner(thing.uid.unwrap_or(0), thing.gid.unwrap_or(0));
            }
            if let Some(mtime) = thing.mtime {
                entry = entry.mtime(mtime);
            }
            given.push(entry);
        }
        let mut hasher = ooci::Hasher::new();
        let mut counted = Counted(&mut hasher, 0);
        match write_layer(given, mtime, &mut counted) {
            Ok(()) => {
                let size = counted.1;
                Ok((hasher.finish().to_string(), size))
            }
            Err(error) => Err(error.code().to_string()),
        }
    }

    struct Counted<'a>(&'a mut ooci::Hasher, u64);

    impl std::io::Write for Counted<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            self.1 += bytes.len() as u64;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The cases. What a layer is, its `diff_id`, is worked out here from
    /// the entries: it is the one thing that cannot be written by hand, and
    /// what holds it to being a tar that others read is in the tests of
    /// layers, which read one back with another reader.
    fn cases() -> Vec<Case> {
        let mut cases = Vec::new();
        let mut case = |name: &str, mtime: u64, entries: Vec<Thing>, expect: &str| {
            let (diff_id, tar_size) = match made(&entries, mtime) {
                Ok((diff_id, size)) => (Some(diff_id), Some(size)),
                Err(_) => (None, None),
            };
            cases.push(Case {
                name: name.to_string(),
                mtime,
                entries,
                expect: expect.to_string(),
                diff_id,
                tar_size,
            });
        };
        let long = "opt/a-directory-with-a-name-that-is-long/and-another-that-is-long-as-well/and-a-third/a-file-whose-path-is-over-a-hundred-bytes";
        let part = "a-part-of-thirty-two-bytes-in-it";
        let very_long = format!("deep/{}/file", [part; 9].join("/"));
        let hundred = format!("{}/{}", "d".repeat(49), "f".repeat(50));
        let ok = "ok";

        case("nothing", 0, vec![], ok);
        case("a-file", 0, vec![file("hello", 0o644, b"hello\n")], ok);
        case("an-empty-file", 0, vec![file("empty", 0o644, b"")], ok);
        case(
            "a-file-of-a-block",
            0,
            vec![file("block", 0o644, &[7; 512])],
            ok,
        );
        case(
            "a-file-of-a-block-and-a-byte",
            0,
            vec![file("more", 0o644, &[7; 513])],
            ok,
        );
        case("a-directory", 0, vec![dir("var/empty", 0o700)], ok);
        case(
            "a-directory-that-is-not-given",
            0,
            vec![file("usr/bin/app", 0o755, b"app")],
            ok,
        );
        case(
            "the-time-of-the-layer",
            1_700_000_000,
            vec![file("usr/bin/app", 0o755, b"app")],
            ok,
        );
        let mut timed = file("usr/bin/app", 0o755, b"app");
        timed.mtime = Some(1_600_000_000);
        case("a-time-of-its-own", 1_700_000_000, vec![timed], ok);
        case(
            "an-owner",
            0,
            vec![owned(file("srv/data", 0o640, b"data"), 1000, 100)],
            ok,
        );
        // more than seven octal digits hold: in an extended header
        case(
            "an-owner-of-a-large-number",
            0,
            vec![owned(
                file("srv/data", 0o640, b"data"),
                2_097_152,
                4_294_967_295,
            )],
            ok,
        );
        case(
            "the-largest-owner-a-header-holds",
            0,
            vec![owned(
                file("srv/data", 0o640, b"data"),
                2_097_151,
                2_097_151,
            )],
            ok,
        );
        case(
            "setuid-setgid-and-sticky",
            0,
            vec![file("usr/bin/su", 0o6755, b"su"), dir("tmp", 0o1777)],
            ok,
        );
        case(
            "a-symlink",
            0,
            vec![link("symlink", "usr/bin/sh", "app")],
            ok,
        );
        case(
            "a-symlink-to-anywhere",
            0,
            vec![link("symlink", "etc/dangling", "/nowhere/../at all")],
            ok,
        );
        case(
            "a-symlink-to-a-long-target",
            0,
            vec![link("symlink", "l", long)],
            ok,
        );
        case(
            "a-hard-link",
            0,
            vec![
                owned(file("usr/bin/app", 0o755, b"app"), 5, 6),
                link("hard-link", "usr/bin/app2", "usr/bin/app"),
            ],
            ok,
        );
        case(
            "a-hard-link-to-a-long-path",
            0,
            vec![file(long, 0o644, b"x"), link("hard-link", "zz", long)],
            ok,
        );
        case(
            "whiteout-entries",
            0,
            vec![thing("whiteout", "etc/group"), thing("whiteout", "top")],
            ok,
        );
        case(
            "an-opaque-directory",
            0,
            vec![
                thing("opaque", "opt/tool"),
                file("opt/tool/new", 0o644, b"new"),
            ],
            ok,
        );
        case(
            "an-opaque-root",
            0,
            vec![thing("opaque", ""), file("fresh", 0o644, b"fresh")],
            ok,
        );
        case(
            "a-path-of-a-hundred-bytes",
            0,
            vec![file(&hundred, 0o644, b"x")],
            ok,
        );
        case(
            "a-path-of-a-hundred-and-one-bytes",
            0,
            vec![file(&format!("{hundred}f"), 0o644, b"x")],
            ok,
        );
        case(
            "a-directory-of-a-hundred-bytes-with-its-slash",
            0,
            vec![dir(&"d".repeat(99), 0o755)],
            ok,
        );
        case(
            "a-directory-of-a-hundred-and-one-bytes-with-its-slash",
            0,
            vec![dir(&"d".repeat(100), 0o755)],
            ok,
        );
        case("a-long-path", 0, vec![file(long, 0o644, &[1; 513])], ok);
        case(
            "a-path-of-more-than-255-bytes",
            0,
            vec![file(&very_long, 0o644, &[2; 512])],
            ok,
        );
        case(
            "a-path-that-is-not-ascii",
            0,
            vec![file("caf\u{e9}/\u{65e5}\u{672c}.txt", 0o600, b"not ASCII")],
            ok,
        );
        // in the order of their paths as bytes, whatever order they are in
        let several = vec![
            file("a/b", 0o644, b"x"),
            file("a-b", 0o644, b"sorts between a and a/b"),
            dir("a", 0o750),
            file("B", 0o644, b"upper case is before lower"),
            link("symlink", "a/c", "b"),
        ];
        let mut reversed = several.clone();
        reversed.reverse();
        case("several-in-one-order", 0, several, ok);
        case("several-in-another-order", 0, reversed, ok);

        // what is no layer
        let bad = "invalid-entry";
        for (name, path) in [
            ("an-empty-path", ""),
            ("a-path-from-the-root", "/etc/passwd"),
            ("a-path-that-ends-with-a-slash", "etc/"),
            ("an-empty-part", "etc//passwd"),
            ("a-part-that-is-a-dot", "etc/./passwd"),
            ("a-part-that-is-two-dots", "etc/../passwd"),
            ("a-whiteout", "etc/.wh.passwd"),
            ("an-opaque-whiteout", "etc/.wh..wh..opq"),
        ] {
            case(name, 0, vec![file(path, 0o644, b"x")], bad);
        }
        case(
            "a-mode-of-more-than-twelve-bits",
            0,
            vec![file("a", 0o100644, b"x")],
            bad,
        );
        case(
            "a-symlink-to-nothing",
            0,
            vec![link("symlink", "a", "")],
            bad,
        );
        case(
            "a-path-twice",
            0,
            vec![file("a", 0o644, b"x"), dir("a", 0o755)],
            "duplicate-entry",
        );
        case(
            "in-a-file",
            0,
            vec![file("a", 0o644, b"x"), file("a/b", 0o644, b"x")],
            "not-a-directory",
        );
        case(
            "in-a-symlink",
            0,
            vec![link("symlink", "a", "b"), file("a/b", 0o644, b"x")],
            "not-a-directory",
        );
        let hard = "invalid-hard-link";
        case(
            "a-hard-link-to-nothing",
            0,
            vec![link("hard-link", "b", "a")],
            hard,
        );
        case(
            "a-hard-link-to-what-is-after-it",
            0,
            vec![file("b", 0o644, b"x"), link("hard-link", "a", "b")],
            hard,
        );
        case(
            "a-hard-link-to-a-directory",
            0,
            vec![dir("a", 0o755), link("hard-link", "b", "a")],
            hard,
        );
        case(
            "a-hard-link-to-a-hard-link",
            0,
            vec![
                file("a", 0o644, b"x"),
                link("hard-link", "b", "a"),
                link("hard-link", "c", "b"),
            ],
            hard,
        );
        let mut short = file("a", 0o644, b"four");
        short.size = Some(5);
        case(
            "a-file-of-fewer-bytes-than-it-says",
            0,
            vec![short.clone()],
            "size-mismatch",
        );
        short.size = Some(3);
        case(
            "a-file-of-more-bytes-than-it-says",
            0,
            vec![short],
            "size-mismatch",
        );
        cases
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            match made(&case.entries, case.mtime) {
                Ok((diff_id, size)) => {
                    assert_eq!(case.expect, "ok", "{}", case.name);
                    assert_eq!(Some(diff_id), case.diff_id, "{}", case.name);
                    assert_eq!(Some(size), case.tar_size, "{}", case.name);
                    assert_eq!(size % 512, 0, "{}", case.name);
                }
                Err(code) => {
                    assert_eq!(case.expect, code, "{}", case.name);
                    assert_eq!(
                        (&case.diff_id, &case.tar_size),
                        (&None, &None),
                        "{}",
                        case.name
                    );
                }
            }
        }
        // the same entries in another order are the same layer
        let of = |name: &str| {
            cases
                .iter()
                .find(|case| case.name == name)
                .unwrap()
                .diff_id
                .clone()
        };
        assert_eq!(of("several-in-one-order"), of("several-in-another-order"));
        assert_ne!(of("the-time-of-the-layer"), of("a-time-of-its-own"));
    }

    /// A layer of nothing is two blocks of zeros, which is a digest that
    /// does not come from here.
    #[test]
    fn a_layer_of_nothing_is_the_digest_everybody_has_for_it() {
        let nothing = cases()
            .into_iter()
            .find(|case| case.name == "nothing")
            .unwrap();
        assert_eq!(nothing.tar_size, Some(1024));
        assert_eq!(
            nothing.diff_id.as_deref(),
            Some("sha256:5f70bf18a086007016e948b04aed3b82103a36bea41755b6cddfaf10ace3c6ef")
        );
    }

    vectors!("layers.json");
}

mod platforms {
    use super::*;
    use ooci::Platform;

    /// A platform as an index or a configuration has one.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Written {
        os: String,
        architecture: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variant: Option<String>,
    }

    impl Written {
        fn platform(&self) -> Platform {
            let platform = Platform::new(&self.os, &self.architecture);
            match &self.variant {
                Some(variant) => platform.variant(variant),
                None => platform,
            }
        }
    }

    /// A case of one of three kinds. `parse`: whether `text` names a
    /// platform, and what it is `written` back as. `normal`: the `platform`
    /// and its `normal` form. `matches`: whether the platform `has` is one
    /// that is asked for as `wanted`, and whether the two are the `same`.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Case {
        name: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        written: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        platform: Option<Written>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal: Option<Written>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wanted: Option<Written>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        has: Option<Written>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        matches: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        same: Option<bool>,
        /// `ok`, or the code of the error.
        expect: String,
    }

    fn w(text: &str) -> Written {
        let mut parts = text.split('/');
        Written {
            os: parts.next().unwrap().to_string(),
            architecture: parts.next().unwrap().to_string(),
            variant: parts.next().map(str::to_string),
        }
    }

    /// The cases, with what is expected of each written out by hand.
    fn cases() -> Vec<Case> {
        let parse = |text: &str, written: &str| Case {
            name: format!("parse-{}", text.replace('/', "-")),
            kind: "parse".to_string(),
            text: Some(text.to_string()),
            written: Some(written.to_string()),
            expect: "ok".to_string(),
            ..Case::default()
        };
        let bad = |name: &str, text: &str| Case {
            name: format!("parse-{name}"),
            kind: "parse".to_string(),
            text: Some(text.to_string()),
            expect: "invalid-platform".to_string(),
            ..Case::default()
        };
        let normal = |platform: &str, normal: &str| Case {
            name: format!("normal-{}", platform.replace('/', "-")),
            kind: "normal".to_string(),
            platform: Some(w(platform)),
            normal: Some(w(normal)),
            expect: "ok".to_string(),
            ..Case::default()
        };
        let matches = |wanted: &str, has: &str, matches: bool, same: bool| Case {
            name: format!("{}-and-{}", wanted.replace('/', "-"), has.replace('/', "-")),
            kind: "matches".to_string(),
            wanted: Some(w(wanted)),
            has: Some(w(has)),
            matches: Some(matches),
            same: Some(same),
            expect: "ok".to_string(),
            ..Case::default()
        };
        vec![
            // what is read is written back in its normal form
            parse("linux/arm64", "linux/arm64"),
            parse("linux/amd64", "linux/amd64"),
            parse("linux/arm64/v8", "linux/arm64"),
            parse("linux/arm64/8", "linux/arm64"),
            parse("linux/arm64/v9", "linux/arm64/v9"),
            parse("linux/aarch64", "linux/arm64"),
            parse("linux/aarch64/v8", "linux/arm64"),
            parse("linux/x86_64", "linux/amd64"),
            parse("linux/x86-64", "linux/amd64"),
            parse("linux/amd64/v1", "linux/amd64"),
            parse("linux/amd64/v2", "linux/amd64/v2"),
            parse("linux/x86_64/v3", "linux/amd64/v3"),
            parse("linux/arm", "linux/arm/v7"),
            parse("linux/arm/v7", "linux/arm/v7"),
            parse("linux/arm/7", "linux/arm/v7"),
            parse("linux/arm/v6", "linux/arm/v6"),
            parse("linux/arm/6", "linux/arm/v6"),
            parse("linux/arm/5", "linux/arm/v5"),
            parse("linux/arm/8", "linux/arm/v8"),
            parse("linux/armhf", "linux/arm/v7"),
            parse("linux/armel", "linux/arm/v6"),
            parse("linux/i386", "linux/386"),
            parse("linux/386", "linux/386"),
            parse("Linux/ARM64", "linux/arm64"),
            parse("LINUX/AArch64/V8", "linux/arm64"),
            parse("macos/arm64", "darwin/arm64"),
            parse("darwin/arm64", "darwin/arm64"),
            parse("windows/amd64", "windows/amd64"),
            parse("linux/riscv64", "linux/riscv64"),
            parse("linux/ppc64le", "linux/ppc64le"),
            parse("linux/s390x", "linux/s390x"),
            parse("linux/mips64le/softfloat", "linux/mips64le/softfloat"),
            parse("wasip1/wasm", "wasip1/wasm"),
            bad("empty", ""),
            bad("one-part", "linux"),
            bad("four-parts", "linux/arm64/v8/x"),
            bad("an-empty-architecture", "linux/"),
            bad("an-empty-os", "/arm64"),
            bad("an-empty-variant", "linux/arm64/"),
            bad("a-space", "linux/arm 64"),
            bad("not-ascii", "linux/arm\u{e9}"),
            // what is written in an index or a configuration, and its
            // normal form
            normal("linux/arm64/v8", "linux/arm64"),
            normal("linux/aarch64", "linux/arm64"),
            normal("linux/arm", "linux/arm/v7"),
            normal("linux/armhf", "linux/arm/v7"),
            normal("linux/armel/v7", "linux/arm/v6"),
            normal("linux/amd64/v1", "linux/amd64"),
            normal("linux/x86_64/v1", "linux/amd64"),
            normal("linux/amd64/V1", "linux/amd64"),
            normal("Linux/AMD64", "linux/amd64"),
            normal("linux/arm64/v9", "linux/arm64/v9"),
            normal("linux/riscv64/v8", "linux/riscv64/v8"),
            // whether what an index has is what is asked for: the same os
            // and architecture, and the same variant where what is asked
            // for has one, each in its normal form
            matches("linux/arm64", "linux/arm64", true, true),
            matches("linux/arm64", "linux/arm64/v8", true, true),
            matches("linux/arm64/v8", "linux/arm64", true, true),
            matches("linux/aarch64", "linux/arm64/v8", true, true),
            matches("linux/arm64", "linux/arm64/v9", true, false),
            matches("linux/arm64/v9", "linux/arm64", false, false),
            matches("linux/arm64/v9", "linux/arm64/v8", false, false),
            matches("linux/arm", "linux/arm/v7", true, true),
            matches("linux/arm/v7", "linux/arm", true, true),
            matches("linux/arm", "linux/arm/v6", false, false),
            matches("linux/arm/v6", "linux/arm", false, false),
            matches("linux/amd64", "linux/amd64/v1", true, true),
            matches("linux/amd64/v1", "linux/amd64", true, true),
            matches("linux/amd64", "linux/amd64/v3", true, false),
            matches("linux/amd64/v3", "linux/amd64", false, false),
            matches("linux/x86_64", "linux/amd64", true, true),
            matches("linux/amd64", "linux/arm64", false, false),
            matches("linux/arm64", "darwin/arm64", false, false),
            matches("macos/arm64", "darwin/arm64", true, true),
            matches("linux/arm", "linux/arm64", false, false),
        ]
    }

    fn run(cases: &[Case]) {
        unique(cases.iter().map(|case| case.name.as_str()).collect());
        for case in cases {
            let name = &case.name;
            match case.kind.as_str() {
                "parse" => match case.text.as_deref().unwrap().parse::<Platform>() {
                    Ok(platform) => {
                        assert_eq!(case.expect, "ok", "{name}");
                        assert_eq!(Some(platform.to_string()), case.written, "{name}");
                        // what is written back is read as the same
                        let again: Platform = platform.to_string().parse().unwrap();
                        assert_eq!(again, platform, "{name}");
                    }
                    Err(error) => assert_eq!(case.expect, error.code(), "{name}"),
                },
                "normal" => {
                    let platform = case.platform.as_ref().unwrap().platform();
                    let normal = case.normal.as_ref().unwrap().platform();
                    assert_eq!(platform.normalized(), normal, "{name}");
                    assert_eq!(normal.normalized(), normal, "{name}");
                }
                "matches" => {
                    let wanted = case.wanted.as_ref().unwrap().platform();
                    let has = case.has.as_ref().unwrap().platform();
                    assert_eq!(Some(wanted.matches(&has)), case.matches, "{name}");
                    assert_eq!(Some(wanted.same(&has)), case.same, "{name}");
                    assert_eq!(Some(has.same(&wanted)), case.same, "{name}");
                }
                other => panic!("{name}: {other:?} is no kind of case"),
            }
        }
    }

    vectors!("platforms.json");
}
