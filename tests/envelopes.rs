//! Which envelopes are signatures of an image by its publisher, and why the
//! others are not.
//!
//! The cases are test vectors: `testdata/vectors/envelopes.json` is written
//! from them, and another implementation is held to the same file. They are
//! made with keys that are made here and kept nowhere, so the file is other
//! bytes each time it is written, and what is checked of the committed copy
//! is that it has these cases with these verdicts, and that each verdict is
//! what verifying the case gives.
//!
//!     cargo test --test envelopes -- --ignored regenerate_vectors

mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use common::signing::{ISSUED, NOW, Parts, Pki, SIGNED, key, payload, protected, x5c};
use ooci::opki::{Algorithm, DomainTrust, SigningKey};
use ooci::{Descriptor, Digest, Name, Trust, media_type, verify_envelope};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use time::{Duration, OffsetDateTime};

/// A case: whether `envelope_b64` is a signature of `image`, which is an
/// image named `image_name`, by its publisher, whose trust is `trust`, for
/// a verifier whose clock says `now`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Case {
    name: String,
    image_name: String,
    /// What names the image: its media type, its digest and its size.
    image: Descriptor,
    /// The envelope, as the bytes of the blob it is.
    envelope_b64: String,
    /// `snapshot`: the signer's chain is the one `trust` has for its key.
    /// `roots`: the roots are `trust`'s, and the chain is the envelope's.
    trust_kind: String,
    trust: DomainTrust,
    #[serde(with = "time::serde::rfc3339")]
    now: OffsetDateTime,
    /// `ok`, or the code of the error.
    expect: String,
}

impl Case {
    fn run(&self) -> String {
        let name: Name = self.image_name.parse().unwrap();
        let envelope = STANDARD.decode(&self.envelope_b64).unwrap();
        let trust = match self.trust_kind.as_str() {
            "snapshot" => Trust::snapshot(self.trust.clone()),
            "roots" => Trust::roots(self.trust.clone()),
            other => panic!("{}: {other:?} is no kind of trust", self.name),
        };
        match verify_envelope(&envelope, &self.image, &name, &trust, self.now) {
            Ok(_) => "ok".to_string(),
            Err(error) => error.code().to_string(),
        }
    }
}

/// The cases, each with the verdict that is expected of it written out by
/// hand.
fn cases() -> Vec<Case> {
    let pki = Pki::new("acme.com", Algorithm::EcdsaP256);
    let theirs = Pki::new("other.example", Algorithm::EcdsaP256);
    let image = Descriptor::new(media_type::OCI_INDEX, Digest::of(b"an image"), 8);
    let payload_text = payload(&image).to_string();
    let mut cases: Vec<Case> = Vec::new();
    let mut case = |name: &str, envelope: Vec<u8>, kind: &str, trust: DomainTrust, expect: &str| {
        cases.push(Case {
            name: name.to_string(),
            image_name: "acme.com/tools/app".to_string(),
            image: image.clone(),
            envelope_b64: STANDARD.encode(envelope),
            trust_kind: kind.to_string(),
            trust,
            now: NOW,
            expect: expect.to_string(),
        });
    };
    let whole = || pki.trust(NOW);
    // a signature by the publisher's signer, with the protected header
    // changed before it is signed
    let signed = |change: &dyn Fn(&mut Value)| {
        let mut header = protected();
        change(&mut header);
        Parts::signed(
            &pki.signer_key,
            &pki.chain(),
            &header.to_string(),
            &payload_text,
        )
    };
    let good = || Parts::of(&pki, &image);
    let scheme = "io.cncf.notary.signingScheme";
    let expiry = "io.cncf.notary.expiry";
    let time = "io.cncf.notary.signingTime";

    // what holds
    case("a-signature", good().envelope(), "snapshot", whole(), "ok");
    case(
        "the-roots-alone",
        good().envelope(),
        "roots",
        pki.roots(NOW),
        "ok",
    );
    let with_offset = signed(&|h| h[time] = "2026-06-01T19:00:00-05:00".into());
    case(
        "a-time-with-an-offset",
        with_offset.envelope(),
        "snapshot",
        whole(),
        "ok",
    );
    let extra = signed(&|h| h["com.example.build"] = "123".into());
    case(
        "a-header-that-is-not-critical",
        extra.envelope(),
        "snapshot",
        whole(),
        "ok",
    );
    let later = signed(&|h| {
        h[expiry] = "2026-06-03T00:00:01Z".into();
        h["crit"] = json!([scheme, expiry]);
    });
    case(
        "an-expiry-that-has-not-come",
        later.envelope(),
        "snapshot",
        whole(),
        "ok",
    );
    let mut alone = good();
    alone.header = json!({"x5c": x5c(std::slice::from_ref(&pki.signer))}).to_string();
    case(
        "the-signer's-certificate-alone",
        alone.envelope(),
        "snapshot",
        whole(),
        "ok",
    );
    let mut agent = good();
    agent.header = json!({"x5c": x5c(&pki.chain()), "io.cncf.notary.signingAgent": 1, "other": {}})
        .to_string();
    case(
        "a-header-nobody-signed-is-not-read",
        agent.envelope(),
        "snapshot",
        whole(),
        "ok",
    );

    // what is not an envelope
    let bad = "invalid-envelope";
    let text = |envelope: &Parts| String::from_utf8(envelope.envelope()).unwrap();
    let mut written = |name: &str, envelope: String, expect: &str| {
        case(name, envelope.into_bytes(), "snapshot", whole(), expect);
    };
    written("not-json", "not json".to_string(), bad);
    written("empty", String::new(), bad);
    written("an-array", format!("[{}]", text(&good())), bad);
    written("something-after-it", format!("{} {{}}", text(&good())), bad);
    let more = text(&good()).replacen('{', r#"{"signatures":[],"#, 1);
    written("a-field-that-is-no-part-of-one", more, bad);
    for part in ["payload", "protected", "header", "signature"] {
        let value: Value = serde_json::from_slice(&good().envelope()).unwrap();
        let mut value = value.as_object().unwrap().clone();
        value.remove(part);
        written(&format!("no-{part}"), Value::Object(value).to_string(), bad);
    }
    let twice = text(&good()).replacen('{', r#"{"payload":"e30","#, 1);
    written("a-payload-written-twice", twice, bad);
    let payload_is = |text: &str| {
        let value: Value = serde_json::from_slice(&good().envelope()).unwrap();
        let mut value = value.as_object().unwrap().clone();
        let payload = value["payload"].as_str().unwrap().to_string();
        value.insert("payload".to_string(), text.replace("{}", &payload).into());
        Value::Object(value).to_string()
    };
    written("a-padded-payload", payload_is("{}=="), bad);
    written("a-payload-with-a-space", payload_is("{} "), bad);
    written("a-payload-that-is-not-base64url", payload_is("+/{}"), bad);
    // The last digit of a signature's 86 has two bits that are no part of
    // its 64 bytes. With one of them set it is the same bytes to whoever
    // does not look, and another envelope: there is one way to write it.
    let loose = {
        let envelope = text(&good());
        let (before, _) = envelope.rsplit_once("\"}").unwrap();
        let (before, last) = before.split_at(before.len() - 1);
        let digits = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let at = digits.find(last).unwrap();
        assert_eq!(
            at % 4,
            0,
            "the last digit of 64 bytes has two bits to spare"
        );
        format!("{before}{}\"}}", &digits[at + 1..at + 2])
    };
    written("a-signature-that-is-written-another-way", loose, bad);
    written(
        "a-payload-that-is-not-a-string",
        payload_is("{}")
            .replace("\"payload\":\"", "\"payload\":[\"")
            .replacen("\",\"protected\"", "\"],\"protected\"", 1),
        bad,
    );
    let raw =
        |protected: &str| Parts::signed(&pki.signer_key, &pki.chain(), protected, &payload_text);
    written(
        "a-protected-header-that-is-not-json",
        text(&raw("alg=ES256")),
        bad,
    );
    written("a-protected-header-that-is-an-array", text(&raw("[]")), bad);
    let doubled = protected()
        .to_string()
        .replacen('{', r#"{"alg":"none","#, 1);
    written("an-algorithm-written-twice", text(&raw(&doubled)), bad);
    for (name, alg) in [
        ("none", "none"),
        ("hmac", "HS256"),
        ("rsa-pkcs1", "RS256"),
        ("eddsa", "EdDSA"),
        ("lower-case", "es256"),
    ] {
        let weak = signed(&|h| h["alg"] = alg.into());
        written(&format!("the-algorithm-{name}"), text(&weak), bad);
    }
    let without = |name: &'static str| {
        signed(&|h| h.as_object_mut().unwrap().remove(name).map(|_| ()).unwrap())
    };
    written("no-algorithm", text(&without("alg")), bad);
    written("no-content-type", text(&without("cty")), bad);
    written("no-crit", text(&without("crit")), bad);
    written("no-signing-scheme", text(&without(scheme)), bad);
    written("no-signing-time", text(&without(time)), bad);
    written(
        "crit-with-nothing",
        text(&signed(&|h| h["crit"] = json!([]))),
        bad,
    );
    written(
        "crit-that-is-not-an-array",
        text(&signed(&|h| h["crit"] = scheme.into())),
        bad,
    );
    written(
        "crit-names-the-algorithm",
        text(&signed(&|h| h["crit"] = json!([scheme, "alg"]))),
        bad,
    );
    written(
        "crit-names-what-is-not-there",
        text(&signed(&|h| h["crit"] = json!([scheme, expiry]))),
        bad,
    );
    written(
        "crit-names-one-twice",
        text(&signed(&|h| h["crit"] = json!([scheme, scheme]))),
        bad,
    );
    let uncritical = signed(&|h| h[expiry] = "2026-06-03T00:00:01Z".into());
    written("an-expiry-that-crit-does-not-name", text(&uncritical), bad);
    written(
        "a-scheme-nobody-knows",
        text(&signed(&|h| h[scheme] = "notary.pgp".into())),
        bad,
    );
    written(
        "a-signing-time-that-is-not-a-time",
        text(&signed(&|h| h[time] = "yesterday".into())),
        bad,
    );
    written(
        "a-signing-time-with-no-offset",
        text(&signed(&|h| h[time] = "2026-06-02T00:00:00".into())),
        bad,
    );
    written(
        "a-signing-time-that-is-a-number",
        text(&signed(&|h| h[time] = 1780358400.into())),
        bad,
    );
    let authentic = signed(&|h| {
        h["io.cncf.notary.authenticSigningTime"] = "2026-06-02T00:00:00Z".into();
        h["crit"] = json!([scheme, "io.cncf.notary.authenticSigningTime"]);
    });
    written(
        "an-authentic-signing-time-of-the-wrong-scheme",
        text(&authentic),
        bad,
    );
    let header = |header: Value| {
        let mut parts = good();
        parts.header = header.to_string();
        text(&parts)
    };
    written("no-certificates", header(json!({})), bad);
    written(
        "certificates-that-are-none",
        header(json!({"x5c": []})),
        bad,
    );
    written(
        "certificates-that-are-not-an-array",
        header(json!({"x5c": "x"})),
        bad,
    );
    written(
        "a-certificate-that-is-not-base64",
        header(json!({"x5c": ["!"]})),
        bad,
    );
    let url = STANDARD
        .encode(pki.signer.to_der())
        .replace('+', "-")
        .replace('/', "_");
    written(
        "a-certificate-that-is-base64url",
        header(json!({"x5c": [url.trim_end_matches('=')]})),
        bad,
    );
    let mut twice = good();
    twice.header = twice.header.replacen('{', r#"{"x5c":[],"#, 1);
    written("certificates-written-twice", text(&twice), bad);
    let mut short = good();
    short.signature.pop();
    written("a-signature-of-63-bytes", text(&short), bad);
    let mut der = good();
    der.signature = [
        &[0x30, 0x44, 0x02, 0x20][..],
        &der.signature[..32],
        &[0x02, 0x20],
        &der.signature[32..],
    ]
    .concat();
    written("a-signature-written-as-der", text(&der), bad);

    // what is one, of a kind that is not verified
    let not = "unsupported-signature";
    for alg in ["PS256", "PS384", "PS512", "ES384", "ES512"] {
        let other = signed(&|h| h["alg"] = alg.into());
        written(
            &format!("the-algorithm-{}", alg.to_lowercase()),
            text(&other),
            not,
        );
    }
    let authority = signed(&|h| h[scheme] = "notary.x509.signingAuthority".into());
    written("the-scheme-of-a-signing-authority", text(&authority), not);
    written(
        "a-payload-of-another-kind",
        text(&signed(&|h| h["cty"] = "application/json".into())),
        not,
    );
    let plugin = signed(&|h| {
        h["io.cncf.notary.verificationPlugin"] = "com.example.plugin".into();
        h["crit"] = json!([scheme, "io.cncf.notary.verificationPlugin"]);
    });
    written("a-critical-header-nobody-knows", text(&plugin), not);
    written(
        "a-timestamp-of-an-authority",
        header(json!({"x5c": x5c(&pki.chain()), "io.cncf.notary.timestampSignature": "AAAA"})),
        not,
    );

    // whose it is
    case(
        "a-signer-of-another-publisher",
        Parts::of(&theirs, &image).envelope(),
        "snapshot",
        whole(),
        "wrong-publisher",
    );
    case(
        "a-signer-of-another-publisher-under-the-roots",
        Parts::of(&theirs, &image).envelope(),
        "roots",
        pki.roots(NOW),
        "wrong-publisher",
    );
    case(
        "the-trust-of-another-publisher",
        good().envelope(),
        "snapshot",
        theirs.trust(NOW),
        "trust-domain-mismatch",
    );
    case(
        "a-signer-the-publisher-does-not-have",
        good().envelope(),
        "snapshot",
        pki.roots(NOW),
        "certificate-not-found",
    );
    let mut unlisted = whole();
    unlisted.roots.clear();
    case(
        "a-root-the-publisher-does-not-list",
        good().envelope(),
        "snapshot",
        unlisted,
        "root-not-listed",
    );
    let impostor = Pki::new("acme.com", Algorithm::EcdsaP256);
    case(
        "a-root-of-its-own-under-the-roots",
        Parts::of(&impostor, &image).envelope(),
        "roots",
        pki.roots(NOW),
        "root-not-listed",
    );
    case(
        "a-root-of-its-own",
        Parts::of(&impostor, &image).envelope(),
        "snapshot",
        whole(),
        "certificate-not-found",
    );
    case(
        "a-certificate-that-is-not-one",
        header(json!({"x5c": ["AAAA"]})).into_bytes(),
        "snapshot",
        whole(),
        "certificate",
    );
    // an issuer's key is no signer's, whatever it signs
    let by_issuer = Parts::signed(
        &pki.issuer_key,
        &[pki.issuer.clone(), pki.root.clone()],
        &protected().to_string(),
        &payload_text,
    );
    case(
        "an-issuer-that-signs",
        by_issuer.envelope(),
        "snapshot",
        whole(),
        "wrong-role",
    );
    // an Ed25519 signer, which the publisher has, says its signature is
    // ES256
    let ed = Pki::new("acme.com", Algorithm::Ed25519);
    case(
        "a-key-of-another-algorithm",
        Parts::of(&ed, &image).envelope(),
        "snapshot",
        ed.trust(NOW),
        "algorithm-mismatch",
    );
    case(
        "a-stale-snapshot",
        good().envelope(),
        "snapshot",
        pki.trust(NOW - Duration::hours(1)),
        "trust-expired",
    );

    // when it was signed
    let (early_key, early) = pki.another("early", NOW, Duration::days(30));
    let chain = pki.chain_of(&early);
    let before = Parts::signed(&early_key, &chain, &protected().to_string(), &payload_text);
    case(
        "signed-before-the-certificate-was-valid",
        before.envelope(),
        "snapshot",
        common::signing::trust_of(&pki.domain, chain),
        "not-valid-at-signing",
    );
    let (short_key, short) = pki.another("short", ISSUED, Duration::hours(12));
    let chain = pki.chain_of(&short);
    let after = Parts::signed(&short_key, &chain, &protected().to_string(), &payload_text);
    case(
        "signed-after-the-certificate-ran-out",
        after.envelope(),
        "snapshot",
        common::signing::trust_of(&pki.domain, chain),
        "not-valid-at-signing",
    );
    let (brief_key, brief) = pki.another("brief", ISSUED, Duration::hours(36));
    let chain = pki.chain_of(&brief);
    let since = Parts::signed(&brief_key, &chain, &protected().to_string(), &payload_text);
    case(
        "a-certificate-that-ran-out-since",
        since.envelope(),
        "snapshot",
        common::signing::trust_of(&pki.domain, chain.clone()),
        "ok",
    );
    case(
        "a-certificate-that-ran-out-since-under-the-roots",
        since.envelope(),
        "roots",
        pki.roots(NOW),
        "certificate-expired",
    );
    let future = signed(&|h| h[time] = "2026-06-03T00:05:01Z".into());
    case(
        "signed-after-now",
        future.envelope(),
        "snapshot",
        whole(),
        "signed-in-future",
    );
    let skew = signed(&|h| h[time] = "2026-06-03T00:05:00Z".into());
    case(
        "signed-five-minutes-after-now",
        skew.envelope(),
        "snapshot",
        whole(),
        "ok",
    );
    for (name, until, expect) in [
        ("that-has-come", "2026-06-03T00:00:00Z", "signature-expired"),
        ("that-is-past", "2026-06-02T12:00:00Z", "signature-expired"),
    ] {
        let expired = signed(&|h| {
            h[expiry] = until.into();
            h["crit"] = json!([scheme, expiry]);
        });
        case(
            &format!("an-expiry-{name}"),
            expired.envelope(),
            "snapshot",
            whole(),
            expect,
        );
    }

    // what was signed
    let wrong = "bad-signature";
    let mut changed = good();
    changed.payload = payload(&Descriptor::new(
        media_type::OCI_INDEX,
        Digest::of(b"another"),
        8,
    ))
    .to_string();
    case(
        "a-payload-that-was-changed",
        changed.envelope(),
        "snapshot",
        whole(),
        wrong,
    );
    let mut changed = good();
    changed.protected = changed.protected.replace("00:00:00Z", "00:00:01Z");
    case(
        "a-protected-header-that-was-changed",
        changed.envelope(),
        "snapshot",
        whole(),
        wrong,
    );
    let mut changed = good();
    changed.signature[63] ^= 1;
    case(
        "a-signature-that-was-changed",
        changed.envelope(),
        "snapshot",
        whole(),
        wrong,
    );
    let mut zero = good();
    zero.signature = vec![0; 64];
    case(
        "a-signature-of-zeros",
        zero.envelope(),
        "snapshot",
        whole(),
        wrong,
    );
    // another's signature, with the publisher's certificates put on it
    let stranger = key(Algorithm::EcdsaP256);
    let forged = Parts::signed(
        &stranger,
        &pki.chain(),
        &protected().to_string(),
        &payload_text,
    );
    case(
        "a-signature-by-another-key",
        forged.envelope(),
        "snapshot",
        whole(),
        wrong,
    );
    assert_ne!(stranger.key_id(), pki.signer_key.key_id());
    let of = |target: Descriptor| {
        let text = payload(&target).to_string();
        Parts::signed(
            &pki.signer_key,
            &pki.chain(),
            &protected().to_string(),
            &text,
        )
    };
    let target = "wrong-target";
    case(
        "another-image",
        of(Descriptor::new(
            media_type::OCI_INDEX,
            Digest::of(b"another"),
            8,
        ))
        .envelope(),
        "snapshot",
        whole(),
        target,
    );
    case(
        "another-size",
        of(Descriptor::new(
            media_type::OCI_INDEX,
            Digest::of(b"an image"),
            9,
        ))
        .envelope(),
        "snapshot",
        whole(),
        target,
    );
    case(
        "another-media-type",
        of(Descriptor::new(
            media_type::OCI_MANIFEST,
            Digest::of(b"an image"),
            8,
        ))
        .envelope(),
        "snapshot",
        whole(),
        target,
    );
    // a payload that is signed, and is not one
    let odd = |payload: &str| {
        Parts::signed(
            &pki.signer_key,
            &pki.chain(),
            &protected().to_string(),
            payload,
        )
        .envelope()
    };
    case(
        "a-payload-that-is-not-json",
        odd("an image"),
        "snapshot",
        whole(),
        bad,
    );
    case(
        "a-payload-with-no-target",
        odd("{}"),
        "snapshot",
        whole(),
        bad,
    );
    let hex = Digest::of(b"an image").hex().to_string();
    case(
        "a-target-with-no-size",
        odd(&format!(
            r#"{{"targetArtifact":{{"mediaType":"a/b","digest":"sha256:{hex}"}}}}"#
        )),
        "snapshot",
        whole(),
        bad,
    );
    case(
        "a-target-of-another-digest-algorithm",
        odd(&format!(
            r#"{{"targetArtifact":{{"mediaType":"a/b","digest":"sha512:{hex}{hex}","size":8}}}}"#
        )),
        "snapshot",
        whole(),
        bad,
    );
    let doubled = payload_text.replacen(
        "\"digest\":",
        &format!(
            "\"digest\":\"sha256:{}\",\"digest\":",
            Digest::of(b"another").hex()
        ),
        1,
    );
    case(
        "a-target-with-two-digests",
        odd(&doubled),
        "snapshot",
        whole(),
        bad,
    );
    cases
}

fn run(cases: &[Case]) {
    let mut names: Vec<&str> = cases.iter().map(|case| case.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), cases.len(), "two cases have one name");
    for case in cases {
        assert_eq!(case.run(), case.expect, "{}", case.name);
    }
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/vectors/envelopes.json")
}

#[test]
fn envelopes() {
    let cases = cases();
    run(&cases);
    assert!(cases.len() > 80);

    // an envelope of more than a megabyte is not read: it is no case of the
    // vectors, which would be as large
    let pki = Pki::new("acme.com", Algorithm::EcdsaP256);
    let image = cases[0].image.clone();
    let mut large = Parts::of(&pki, &image);
    let padding = "x".repeat(1024 * 1024);
    large.header = json!({"x5c": x5c(&pki.chain()), "padding": padding}).to_string();
    let name: Name = "acme.com/tools/app".parse().unwrap();
    let trust = Trust::snapshot(pki.trust(NOW));
    let error = verify_envelope(&large.envelope(), &image, &name, &trust, NOW).unwrap_err();
    assert_eq!(error.code(), "too-large");
    assert_eq!(
        ooci::Envelope::parse(&large.envelope()).unwrap_err().code(),
        "too-large"
    );
    assert_eq!(SIGNED + Duration::days(1), NOW);
}

/// The committed vectors are these cases, with these verdicts, and each
/// verdict is what verifying the case gives.
#[test]
fn vectors_on_disk() {
    let text = std::fs::read_to_string(path())
        .unwrap_or_else(|error| panic!("{}: {error}; run regenerate_vectors", path().display()));
    let on_disk: Vec<Case> = serde_json::from_str(&text).unwrap();
    run(&on_disk);
    let said = |cases: &[Case]| -> Vec<(String, String)> {
        let each = |case: &Case| (case.name.clone(), case.expect.clone());
        cases.iter().map(each).collect()
    };
    assert!(
        said(&on_disk) == said(&cases()),
        "{} does not have the cases that are built here: run regenerate_vectors",
        path().display()
    );
    // no key is in the file: what is there of a publisher is its
    // certificates
    assert!(!text.contains("PRIVATE"));
}

#[test]
#[ignore = "rewrites the vectors"]
fn regenerate_vectors() {
    let cases = cases();
    run(&cases);
    let lines: Vec<String> = cases
        .iter()
        .map(|case| serde_json::to_string(case).unwrap())
        .collect();
    std::fs::write(path(), format!("[\n{}\n]\n", lines.join(",\n"))).unwrap();
}
