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
