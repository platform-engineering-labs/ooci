//! Signing an image and verifying one, in a store in memory and through a
//! layout.

mod common;

use common::signing::{
    ISSUED, NOW, Parts, Pki, SIGNED, attach, attach_manifest, copy, key, payload, protected,
};
use common::{Watched, get, k, keys, multi, put, same_blobs, single};
use ooci::opki::{Algorithm, Certificate};
use ooci::ostore::{FsStore, MemoryStore, Source, Store};
use ooci::{
    Descriptor, Digest, Envelope, Error, Layout, Limits, Local, Platforms, PublishOptions,
    PullOptions, Reference, Registry, SignOptions, Signer, Trust, media_type, referrers_key,
    referrers_tag_key,
};
use serde_json::{Value, json};
use std::sync::Arc;
use time::Duration;

const APP: &str = "acme.com/tools/app";

fn r(text: &str) -> Reference {
    text.parse().unwrap()
}

/// A store in memory with an image of two platforms published to it as
/// `acme.com/tools/app:2.0`, and the PKI of `acme.com`.
struct Published {
    made: common::Made,
    store: Arc<MemoryStore>,
    registry: Registry,
    reference: Reference,
    image: Descriptor,
    pki: Pki,
}

fn published() -> Published {
    let (made, image, _) = multi();
    let store = Arc::new(MemoryStore::new());
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    Published {
        made,
        store,
        registry,
        reference,
        image,
        pki: Pki::new("acme.com", Algorithm::EcdsaP256),
    }
}

impl Published {
    fn trust(&self) -> Trust {
        Trust::snapshot(self.pki.trust(NOW))
    }

    /// The code that verifying the image gives, with `trust`.
    fn code_with(&self, trust: &Trust) -> &'static str {
        match self.registry.verify(&self.reference, trust, NOW) {
            Ok(_) => "ok",
            Err(error) => error.code(),
        }
    }

    fn code(&self) -> &'static str {
        self.code_with(&self.trust())
    }

    /// Forget every signature of the image.
    fn unsign(&self) {
        let name = self.reference.name();
        for key in [
            referrers_key(name, &self.image.digest),
            referrers_tag_key(name, &self.image.digest),
        ] {
            self.store.delete(&k(&key)).unwrap();
        }
    }

    /// Attach `envelope` as the only signature of the image, and give the
    /// code that verifying it gives.
    fn with(&self, envelope: &[u8]) -> &'static str {
        self.unsign();
        attach(
            &*self.store,
            self.reference.name(),
            &self.image,
            envelope,
            false,
        );
        self.code()
    }
}

#[test]
fn an_image_is_signed_and_verified() {
    let p = published();
    let name = p.reference.name();
    assert_eq!(p.code(), "not-signed");
    let before = keys(&*p.store);

    let signature = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    assert_eq!(signature.media_type, media_type::OCI_MANIFEST);
    assert_eq!(
        signature.artifact_type.as_deref(),
        Some("application/vnd.cncf.notary.signature")
    );

    // who signed it
    let verified = p.registry.verify(&p.reference, &p.trust(), NOW).unwrap();
    assert_eq!(verified.descriptor, p.image);
    assert_eq!(verified.name, *name);
    assert_eq!(verified.signatures.len(), 1);
    assert!(verified.rejected.is_empty());
    let by = &verified.signatures[0].by;
    assert_eq!(verified.signatures[0].digest, signature.digest);
    assert_eq!(by.publisher.as_str(), "acme.com");
    assert_eq!(by.name(), "images");
    assert_eq!(by.key_id(), p.pki.signer.key_id());
    assert_eq!(by.signer, p.pki.signer);
    assert_eq!(by.signed_at, SIGNED);
    assert_eq!(by.expiry, None);
    // what is pulled afterwards is the digest that was verified
    let pinned = verified.reference();
    assert_eq!(pinned.to_string(), format!("{APP}@{}", p.image.digest));

    // what was written: the envelope and the empty configuration as blobs,
    // the signature's manifest, the list of what refers to the image, and
    // the same list under the tag clients fall back to
    let manifest: Value = serde_json::from_slice(&get(
        &*p.store,
        &format!("v2/{APP}/manifests/{}", signature.digest),
    ))
    .unwrap();
    let envelope_digest = manifest["layers"][0]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let empty = Digest::of(b"{}");
    let immutable = "public, max-age=31536000, immutable";
    let index = media_type::OCI_INDEX;
    let mut expected = vec![
        (
            format!("v2/{APP}/blobs/{empty}"),
            "application/octet-stream",
            immutable,
        ),
        (
            format!("v2/{APP}/blobs/{envelope_digest}"),
            "application/octet-stream",
            immutable,
        ),
        (
            format!("v2/{APP}/manifests/{}", signature.digest),
            media_type::OCI_MANIFEST,
            immutable,
        ),
        (referrers_key(name, &p.image.digest), index, "no-cache"),
        (referrers_tag_key(name, &p.image.digest), index, "no-cache"),
    ];
    assert_eq!(
        expected[3].0,
        format!("v2/{APP}/referrers/sha256:{}", p.image.digest.hex())
    );
    assert_eq!(
        expected[4].0,
        format!("v2/{APP}/manifests/sha256-{}", p.image.digest.hex())
    );
    expected.sort();
    let added: Vec<String> = keys(&*p.store)
        .into_iter()
        .filter(|key| !before.contains(key))
        .collect();
    let found: Vec<(String, String, String)> = added
        .iter()
        .map(|key| {
            let kind = p.store.media_type(&k(key)).unwrap().unwrap();
            (key.clone(), kind, p.store.cache_control(&k(key)).unwrap())
        })
        .collect();
    let expected: Vec<(String, String, String)> = expected
        .into_iter()
        .map(|(key, kind, kept)| (key, kind.to_string(), kept.to_string()))
        .collect();
    assert_eq!(found, expected);

    // the manifest is as the specification has one
    assert_eq!(manifest["mediaType"], media_type::OCI_MANIFEST);
    assert_eq!(
        manifest["artifactType"],
        "application/vnd.cncf.notary.signature"
    );
    assert_eq!(
        manifest["config"],
        json!({"mediaType": "application/vnd.oci.empty.v1+json", "digest": empty, "size": 2})
    );
    assert_eq!(manifest["layers"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["layers"][0]["mediaType"], "application/jose+json");
    assert_eq!(manifest["subject"], serde_json::to_value(&p.image).unwrap());
    let thumbprints: Vec<String> = p
        .pki
        .chain()
        .iter()
        .map(|certificate| Digest::of(certificate.to_der()).hex().to_string())
        .collect();
    let annotation = "io.cncf.notary.x509chain.thumbprint#S256";
    assert_eq!(
        manifest["annotations"][annotation],
        serde_json::to_string(&thumbprints).unwrap()
    );
    assert_eq!(
        manifest["annotations"]["org.opencontainers.image.created"],
        "2026-06-02T00:00:00Z"
    );

    // the list is an index with the signature in it, with its kind and its
    // annotations, and the tag has the same bytes
    let list = get(&*p.store, &referrers_key(name, &p.image.digest));
    assert_eq!(
        list,
        get(&*p.store, &referrers_tag_key(name, &p.image.digest))
    );
    let list: Value = serde_json::from_slice(&list).unwrap();
    assert_eq!(list["schemaVersion"], 2);
    assert_eq!(list["mediaType"], index);
    assert_eq!(list["manifests"], json!([signature]));
    assert_eq!(list["manifests"][0]["annotations"], manifest["annotations"]);
    let listed = p.registry.referrers(name, &p.image.digest).unwrap();
    assert_eq!(listed, std::slice::from_ref(&signature));
    assert!(
        p.registry
            .referrers(name, &signature.digest)
            .unwrap()
            .is_empty()
    );

    // the signature's manifest, the list and the tag each say the digest of
    // their own bytes beside them, and the blobs say nothing
    for key in &added {
        let said = p.store.metadata(&k(key)).unwrap().unwrap();
        match key.contains("/blobs/") {
            true => assert!(said.is_empty(), "{key}"),
            false => {
                let digest = Digest::of(&get(&*p.store, key)).to_string();
                assert_eq!(said.get("dockercontentdigest"), Some(&digest), "{key}");
            }
        }
    }
    // a list and a tag that do not say it, as an earlier signing wrote
    // them, are written again when the image is signed again
    for key in [
        referrers_key(name, &p.image.digest),
        referrers_tag_key(name, &p.image.digest),
    ] {
        put(&*p.store, &key, &get(&*p.store, &key));
        assert!(p.store.metadata(&k(&key)).unwrap().unwrap().is_empty());
    }
    p.registry
        .publish_with(
            &p.made.layout,
            Local::Named("app"),
            &p.reference,
            &PublishOptions::default(),
        )
        .unwrap();
    let again = Layout::create(p.made.dir.path().join("with-signature")).unwrap();
    let mut with = PullOptions::default();
    with.referrers = true;
    p.registry.pull_with(&p.reference, &again, &with).unwrap();
    let mut send = PublishOptions::default();
    send.referrers = true;
    p.registry
        .publish_with(&again, Local::Digest(&p.image.digest), &p.reference, &send)
        .unwrap();
    for key in [
        referrers_key(name, &p.image.digest),
        referrers_tag_key(name, &p.image.digest),
    ] {
        let said = p.store.metadata(&k(&key)).unwrap().unwrap();
        let digest = Digest::of(&get(&*p.store, &key)).to_string();
        assert_eq!(said.get("dockercontentdigest"), Some(&digest), "{key}");
    }
    assert_eq!(
        p.registry.referrers(name, &p.image.digest).unwrap().len(),
        1
    );

    // the envelope, as it is written
    let envelope = get(&*p.store, &format!("v2/{APP}/blobs/{envelope_digest}"));
    let read: Value = serde_json::from_slice(&envelope).unwrap();
    let decode = |name: &str| -> Value {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(read[name].as_str().unwrap())
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    assert_eq!(decode("protected"), protected());
    assert_eq!(decode("payload"), payload(&p.image));
    assert_eq!(read["header"]["x5c"], common::signing::x5c(&p.pki.chain()));
    assert_eq!(
        read["header"]["io.cncf.notary.signingAgent"],
        concat!("ooci/", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(read.as_object().unwrap().len(), 4);
    let parsed = Envelope::parse(&envelope).unwrap();
    assert_eq!(parsed.signing_time(), SIGNED);
    assert_eq!(parsed.chain().len(), 3);

    // publishing the image again touches none of it
    p.registry
        .publish(&p.made.layout, Local::Named("app"), &p.reference)
        .unwrap();
    assert_eq!(p.code(), "ok");
    // by its digest it is verified as well, and another tag of the same
    // image is signed with it: what is signed is the digest
    assert!(p.registry.verify(&pinned, &p.trust(), NOW).is_ok());
    p.registry
        .publish(
            &p.made.layout,
            Local::Named("app"),
            &r("acme.com/tools/app:stable"),
        )
        .unwrap();
    assert!(
        p.registry
            .verify(&r("acme.com/tools/app:stable"), &p.trust(), NOW)
            .is_ok()
    );
    // under another name it is another image, and is not signed
    let other = r("acme.com/tools/other:2.0");
    p.registry
        .publish(&p.made.layout, Local::Named("app"), &other)
        .unwrap();
    let error = p.registry.verify(&other, &p.trust(), NOW).unwrap_err();
    assert_eq!(error.code(), "not-signed");
}

#[test]
fn trust_is_a_snapshot_or_the_roots() {
    let p = published();
    p.registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();

    // a snapshot is all there is: a signer whose certificate is not in it
    // does not exist, and neither does an issuer
    assert_eq!(p.code(), "ok");
    let roots = p.pki.roots(NOW);
    assert_eq!(
        p.code_with(&Trust::snapshot(roots.clone())),
        "certificate-not-found"
    );
    let mut no_issuer = p.pki.trust(NOW);
    no_issuer
        .certs
        .retain(|certificate| *certificate != p.pki.issuer);
    assert_eq!(
        p.code_with(&Trust::snapshot(no_issuer)),
        "certificate-not-found"
    );
    let mut unlisted = p.pki.trust(NOW);
    unlisted.roots.clear();
    assert_eq!(p.code_with(&Trust::snapshot(unlisted)), "root-not-listed");
    // of another domain, or stale, it is no trust for this image
    let other = Pki::new("other.example", Algorithm::EcdsaP256);
    assert_eq!(
        p.code_with(&Trust::snapshot(other.trust(NOW))),
        "trust-domain-mismatch"
    );
    let stale = p.pki.trust(NOW - Duration::hours(1));
    assert_eq!(p.code_with(&Trust::snapshot(stale)), "trust-expired");

    // with the roots alone, the chain is the one the signature has
    assert_eq!(p.code_with(&Trust::roots(roots)), "ok");
    assert_eq!(p.code_with(&Trust::roots(p.pki.trust(NOW))), "ok");
    // which holds only under a root that the publisher lists: the root a
    // signature has with it is not one for being there
    let theirs = Pki::new("acme.com", Algorithm::EcdsaP256);
    assert_eq!(
        p.code_with(&Trust::roots(theirs.roots(NOW))),
        "root-not-listed"
    );
    assert_eq!(
        p.code_with(&Trust::snapshot(theirs.trust(NOW))),
        "certificate-not-found"
    );

    // and, with the roots alone, only while every certificate is valid: a
    // signer whose certificate has run out since it signed is refused,
    // where a whole snapshot takes what was signed while it was valid
    let (short_key, short) = p.pki.another("short", ISSUED, Duration::hours(36));
    assert!(short.is_valid_at(SIGNED) && !short.is_valid_at(NOW));
    let chain = p.pki.chain_of(&short);
    let signer = Signer::new(short_key, chain.clone()).unwrap();
    p.unsign();
    p.registry.sign(&p.reference, &signer, SIGNED).unwrap();
    let whole = common::signing::trust_of(&p.pki.domain, chain);
    assert_eq!(p.code_with(&Trust::snapshot(whole)), "ok");
    assert_eq!(
        p.code_with(&Trust::roots(p.pki.roots(NOW))),
        "certificate-expired"
    );
}

#[test]
fn signing_again_adds_a_signature_and_two_signers_are_both_found() {
    let p = published();
    let name = p.reference.name();
    let first = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    // the same signer, at the same time: another signature all the same
    let second = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    assert_ne!(first.digest, second.digest);
    let (release_key, release) = p.pki.another("release", ISSUED, Duration::days(30));
    let other = Signer::new(release_key, p.pki.chain_of(&release)).unwrap();
    assert_eq!(other.certificate(), &release);
    assert_eq!(other.domain().as_str(), "acme.com");
    let third = p
        .registry
        .sign(&p.reference, &other, SIGNED + Duration::hours(1))
        .unwrap();

    let listed = p.registry.referrers(name, &p.image.digest).unwrap();
    assert_eq!(listed, [first.clone(), second.clone(), third.clone()]);
    assert_eq!(
        get(&*p.store, &referrers_key(name, &p.image.digest)),
        get(&*p.store, &referrers_tag_key(name, &p.image.digest))
    );

    // with both signers in the publisher's trust, all three hold
    let mut certificates = p.pki.chain();
    certificates.push(release.clone());
    let both = Trust::snapshot(common::signing::trust_of(&p.pki.domain, certificates));
    let verified = p.registry.verify(&p.reference, &both, NOW).unwrap();
    let names: Vec<&str> = verified
        .signatures
        .iter()
        .map(|one| one.by.name())
        .collect();
    assert_eq!(names, ["images", "images", "release"]);
    assert_eq!(verified.signatures[2].digest, third.digest);
    assert_eq!(verified.signatures[2].by.key_id(), release.key_id());

    // with one of them withdrawn, the image is still its publisher's, and
    // what was refused is said with why
    let verified = p.registry.verify(&p.reference, &p.trust(), NOW).unwrap();
    assert_eq!(verified.signatures.len(), 2);
    assert_eq!(verified.rejected.len(), 1);
    assert_eq!(verified.rejected[0].digest, third.digest);
    assert_eq!(verified.rejected[0].error.code(), "certificate-not-found");
}

#[test]
fn who_cannot_sign_is_refused_before_anything_is_written() {
    let p = published();
    let before = keys(&*p.store);

    // only ECDSA P-256 signs: the format has neither of the others
    for algorithm in [Algorithm::Ed25519, Algorithm::RsaSha256] {
        let pki = Pki::new("acme.com", algorithm);
        let error = Signer::new(copy(&pki.signer_key), pki.chain()).unwrap_err();
        assert_eq!(error.code(), "unsupported-key", "{error}");
        assert!(error.to_string().contains(algorithm.as_str()), "{error}");
    }

    // a key and a chain that do not go together
    let pki = &p.pki;
    let signer = |key, chain: Vec<Certificate>| Signer::new(key, chain).map(|_| ());
    let code = |result: ooci::Result<()>| result.unwrap_err().code();
    let other = Pki::new("acme.com", Algorithm::EcdsaP256);
    assert_eq!(
        code(signer(key(Algorithm::EcdsaP256), pki.chain())),
        "invalid-signer"
    );
    assert_eq!(
        code(signer(copy(&pki.signer_key), vec![pki.signer.clone()])),
        "invalid-signer"
    );
    let reversed = vec![pki.root.clone(), pki.issuer.clone(), pki.signer.clone()];
    assert_eq!(
        code(signer(copy(&pki.signer_key), reversed)),
        "invalid-signer"
    );
    let mixed = vec![pki.signer.clone(), other.issuer.clone(), other.root.clone()];
    assert_eq!(code(signer(copy(&pki.signer_key), mixed)), "invalid-signer");
    let unrooted = vec![pki.signer.clone(), pki.issuer.clone(), other.root.clone()];
    assert_eq!(
        code(signer(copy(&pki.signer_key), unrooted)),
        "invalid-signer"
    );
    assert!(signer(copy(&pki.signer_key), pki.chain()).is_ok());
    // from PEM, as a PKI directory has them
    let chain: String = pki.chain().iter().map(Certificate::to_pem).collect();
    let from_pem = Signer::from_pem(&pki.signer_key.to_pkcs8_pem(), &chain).unwrap();
    assert_eq!(from_pem.certificate(), &pki.signer);
    assert_eq!(ooci::certificates(&chain).unwrap(), pki.chain());
    assert!(ooci::certificates("").unwrap().is_empty());
    assert!(ooci::certificates("not a certificate").is_err());

    // who may sign an image is its publisher
    let theirs = Pki::new("other.example", Algorithm::EcdsaP256);
    let error = p
        .registry
        .sign(&p.reference, &theirs.signer(), SIGNED)
        .unwrap_err();
    assert_eq!(error.code(), "wrong-publisher");
    // a certificate that is not valid when it signs
    for at in [ISSUED - Duration::days(1), ISSUED + Duration::days(366)] {
        let error = p
            .registry
            .sign(&p.reference, &pki.signer(), at)
            .unwrap_err();
        assert_eq!(error.code(), "invalid-signer");
    }
    // an image that is not there
    let absent = r("acme.com/tools/app:absent");
    let error = p.registry.sign(&absent, &pki.signer(), SIGNED).unwrap_err();
    assert_eq!(error.code(), "not-found");
    // and a registry that is read
    let reading = Registry::reading(Box::new(p.store.clone()));
    let error = reading
        .sign(&p.reference, &pki.signer(), SIGNED)
        .unwrap_err();
    assert_eq!(error.code(), "read-only");

    assert_eq!(keys(&*p.store), before);
    assert_eq!(p.code(), "not-signed");
}

#[test]
fn a_signature_that_is_not_the_publishers_of_this_image_is_refused() {
    let p = published();
    let good = Parts::of(&p.pki, &p.image);
    assert_eq!(p.with(&good.envelope()), "ok");

    // by another publisher: a signature that is whole, by a signer of
    // another domain, under that domain's own roots
    let theirs = Pki::new("other.example", Algorithm::EcdsaP256);
    assert_eq!(
        p.with(&Parts::of(&theirs, &p.image).envelope()),
        "wrong-publisher"
    );

    // of another image: a signature of this publisher's that is whole,
    // moved to this image
    let (_, another) = single();
    let moved = Parts::of(&p.pki, &another);
    assert_eq!(p.with(&moved.envelope()), "wrong-target");
    // of the same digest, said to be of another size or another kind
    let mut other = p.image.clone();
    other.size += 1;
    assert_eq!(
        p.with(&Parts::of(&p.pki, &other).envelope()),
        "wrong-target"
    );
    let mut other = p.image.clone();
    other.media_type = media_type::OCI_MANIFEST.to_string();
    assert_eq!(
        p.with(&Parts::of(&p.pki, &other).envelope()),
        "wrong-target"
    );

    // what was signed is changed: the payload, the protected header, the
    // signature
    let mut changed = Parts::of(&p.pki, &p.image);
    changed.payload = payload(&another).to_string();
    assert_eq!(p.with(&changed.envelope()), "bad-signature");
    let mut changed = Parts::of(&p.pki, &p.image);
    changed.protected = changed.protected.replace("00:00:00Z", "00:00:01Z");
    assert_eq!(p.with(&changed.envelope()), "bad-signature");
    let mut changed = Parts::of(&p.pki, &p.image);
    changed.signature[40] ^= 1;
    assert_eq!(p.with(&changed.envelope()), "bad-signature");

    // the certificates are another's: the envelope does not sign them, and
    // they are not what is trusted. Another signer of the publisher's that
    // the publisher's trust does not have, and one that it has
    let (_, unknown) = p.pki.another("unknown", ISSUED, Duration::days(30));
    let mut changed = Parts::of(&p.pki, &p.image);
    changed.header = json!({"x5c": common::signing::x5c(&p.pki.chain_of(&unknown))}).to_string();
    assert_eq!(p.with(&changed.envelope()), "certificate-not-found");
    assert_eq!(
        p.code_with(&Trust::roots(p.pki.roots(NOW))),
        "bad-signature"
    );
    changed.header = json!({"x5c": common::signing::x5c(&theirs.chain())}).to_string();
    assert_eq!(p.with(&changed.envelope()), "wrong-publisher");
    // a chain with the signer's certificate alone is enough to say whose
    // key it was: the rest is the publisher's trust
    changed.header =
        json!({"x5c": common::signing::x5c(std::slice::from_ref(&p.pki.signer))}).to_string();
    assert_eq!(p.with(&changed.envelope()), "ok");
    assert_eq!(
        p.code_with(&Trust::roots(p.pki.roots(NOW))),
        "certificate-not-found"
    );
}

#[test]
fn the_times_of_a_signature_are_held_to() {
    let p = published();

    // it runs out when the signer said it does
    let options = SignOptions::at(SIGNED).expiry(NOW - Duration::seconds(1));
    p.registry
        .sign_with(&p.reference, &p.pki.signer(), &options)
        .unwrap();
    assert_eq!(p.code(), "signature-expired");
    p.unsign();
    p.registry
        .sign_with(
            &p.reference,
            &p.pki.signer(),
            &SignOptions::at(SIGNED).expiry(NOW),
        )
        .unwrap();
    assert_eq!(p.code(), "signature-expired");
    p.unsign();
    let later = NOW + Duration::seconds(1);
    p.registry
        .sign_with(
            &p.reference,
            &p.pki.signer(),
            &SignOptions::at(SIGNED).expiry(later),
        )
        .unwrap();
    let verified = p.registry.verify(&p.reference, &p.trust(), NOW).unwrap();
    assert_eq!(verified.signatures[0].by.expiry, Some(later));

    // a signer whose certificate was not yet valid when it says it signed,
    // or no longer
    for (from, days) in [(NOW, 30), (ISSUED, 0)] {
        let (late_key, late) = p.pki.another("late", from, Duration::days(days.max(1)));
        let chain = p.pki.chain_of(&late);
        let text = protected().to_string().replace(
            "2026-06-02T00:00:00Z",
            if days == 0 {
                "2026-06-02T12:00:00Z"
            } else {
                "2026-06-02T00:00:00Z"
            },
        );
        let parts = Parts::signed(&late_key, &chain, &text, &payload(&p.image).to_string());
        p.unsign();
        attach(
            &*p.store,
            p.reference.name(),
            &p.image,
            &parts.envelope(),
            false,
        );
        let trust = Trust::snapshot(common::signing::trust_of(&p.pki.domain, chain));
        assert_eq!(p.code_with(&trust), "not-valid-at-signing", "{from} {days}");
    }

    // a signature that says it was made after now
    let text = protected()
        .to_string()
        .replace("2026-06-02T00:00:00Z", "2026-06-03T00:05:01Z");
    let parts = Parts::signed(
        &p.pki.signer_key,
        &p.pki.chain(),
        &text,
        &payload(&p.image).to_string(),
    );
    assert_eq!(p.with(&parts.envelope()), "signed-in-future");
    // a time is written with whatever offset the signer wrote it with
    let text = protected()
        .to_string()
        .replace("2026-06-02T00:00:00Z", "2026-06-01T19:00:00-05:00");
    let parts = Parts::signed(
        &p.pki.signer_key,
        &p.pki.chain(),
        &text,
        &payload(&p.image).to_string(),
    );
    assert_eq!(p.with(&parts.envelope()), "ok");
}

#[test]
fn a_signature_of_a_kind_that_is_not_verified_says_so() {
    let p = published();
    let name = p.reference.name();
    let payload = payload(&p.image).to_string();
    let signed = |change: &dyn Fn(&mut Value)| {
        let mut header = protected();
        change(&mut header);
        Parts::signed(
            &p.pki.signer_key,
            &p.pki.chain(),
            &header.to_string(),
            &payload,
        )
    };
    let scheme = "io.cncf.notary.signingScheme";

    // a critical header that is not known, as a plugin's is
    let plugin = signed(&|header| {
        header["io.cncf.notary.verificationPlugin"] = "com.example.plugin".into();
        header["crit"] = json!([scheme, "io.cncf.notary.verificationPlugin"]);
    });
    assert_eq!(p.with(&plugin.envelope()), "unsupported-signature");
    // one that is not critical is nothing to a verifier
    let extra = signed(&|header| header["com.example.build"] = "123".into());
    assert_eq!(p.with(&extra.envelope()), "ok");
    // a signing authority's scheme, another algorithm, another payload
    let authority = signed(&|header| {
        header[scheme] = "notary.x509.signingAuthority".into();
    });
    assert_eq!(p.with(&authority.envelope()), "unsupported-signature");
    let pss = signed(&|header| header["alg"] = "PS256".into());
    assert_eq!(p.with(&pss.envelope()), "unsupported-signature");
    let other = signed(&|header| header["cty"] = "application/vnd.example+json".into());
    assert_eq!(p.with(&other.envelope()), "unsupported-signature");
    // a timestamp of a timestamping authority
    let mut stamped = Parts::of(&p.pki, &p.image);
    stamped.header = json!({
        "x5c": common::signing::x5c(&p.pki.chain()),
        "io.cncf.notary.timestampSignature": "AAAA",
    })
    .to_string();
    assert_eq!(p.with(&stamped.envelope()), "unsupported-signature");
    // an algorithm no signature may have is not one that is not verified
    // here: it is no envelope
    for alg in ["none", "HS256", "RS256", "EdDSA", "es256"] {
        let weak = signed(&|header| header["alg"] = alg.into());
        assert_eq!(p.with(&weak.envelope()), "invalid-envelope", "{alg}");
    }

    // a COSE envelope, by the manifest that says it is one
    let good = Parts::of(&p.pki, &p.image).envelope();
    let manifest = |change: &dyn Fn(&mut Value)| {
        let mut manifest = json!({
            "schemaVersion": 2,
            "mediaType": media_type::OCI_MANIFEST,
            "artifactType": "application/vnd.cncf.notary.signature",
            "config": {
                "mediaType": "application/vnd.oci.empty.v1+json",
                "digest": Digest::of(b"{}"),
                "size": 2,
            },
            "layers": [{
                "mediaType": "application/jose+json",
                "digest": Digest::of(&good),
                "size": good.len(),
            }],
            "subject": p.image,
        });
        change(&mut manifest);
        p.unsign();
        put(
            &*p.store,
            &format!("v2/{APP}/blobs/{}", Digest::of(&good)),
            &good,
        );
        attach_manifest(&*p.store, name, &p.image, manifest.to_string().as_bytes());
        p.code()
    };
    assert_eq!(manifest(&|_| {}), "ok");
    assert_eq!(
        manifest(&|m| m["layers"][0]["mediaType"] = "application/cose".into()),
        "unsupported-signature"
    );
    // what is not a signature's manifest
    let bad = "invalid-manifest";
    assert_eq!(
        manifest(&|m| m["layers"][0]["mediaType"] = "text/plain".into()),
        bad
    );
    assert_eq!(manifest(&|m| m["layers"] = json!([])), bad);
    assert_eq!(
        manifest(&|m| {
            let layer = m["layers"][0].clone();
            m["layers"].as_array_mut().unwrap().push(layer);
        }),
        bad
    );
    assert_eq!(
        manifest(&|m| m["artifactType"] = "application/vnd.example".into()),
        bad
    );
    assert_eq!(
        manifest(&|m| m["config"]["mediaType"] = "application/vnd.example".into()),
        bad
    );
    assert_eq!(
        manifest(&|m| m
            .as_object_mut()
            .unwrap()
            .remove("subject")
            .map(|_| ())
            .unwrap()),
        bad
    );
    assert_eq!(
        manifest(&|m| m["mediaType"] = media_type::DOCKER_MANIFEST.into()),
        bad
    );
    // a signature whose manifest names another image as its subject, listed
    // as a signature of this one
    let (_, another) = single();
    assert_eq!(manifest(&|m| m["subject"] = json!(another)), "wrong-target");
    // an envelope that is larger than one is taken to be
    assert_eq!(
        manifest(&|m| m["layers"][0]["size"] = (1024 * 1024 + 1).into()),
        "too-large"
    );
    // as it was written before there was an artifactType, which is how
    // notation 1.3 writes it, it is a signature all the same
    p.unsign();
    attach(&*p.store, name, &p.image, &good, true);
    assert_eq!(p.code(), "ok");
}

#[test]
fn what_a_store_has_for_a_signature_is_checked_against_its_digest() {
    let p = published();
    let name = p.reference.name();
    let signature = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    let manifest_key = format!("v2/{APP}/manifests/{}", signature.digest);
    let manifest = get(&*p.store, &manifest_key);
    let read: Value = serde_json::from_slice(&manifest).unwrap();
    let envelope_key = format!(
        "v2/{APP}/blobs/{}",
        read["layers"][0]["digest"].as_str().unwrap()
    );
    let envelope = get(&*p.store, &envelope_key);

    // the manifest: other bytes of the same size, and of another size
    let mut changed = manifest.clone();
    changed[30] ^= 1;
    put(&*p.store, &manifest_key, &changed);
    assert_eq!(p.code(), "digest-mismatch");
    changed.push(b' ');
    put(&*p.store, &manifest_key, &changed);
    assert_eq!(p.code(), "size-mismatch");
    p.store.delete(&k(&manifest_key)).unwrap();
    assert_eq!(p.code(), "missing-content");
    put(&*p.store, &manifest_key, &manifest);
    assert_eq!(p.code(), "ok");

    // the envelope
    let mut changed = envelope.clone();
    changed[30] ^= 1;
    put(&*p.store, &envelope_key, &changed);
    assert_eq!(p.code(), "digest-mismatch");
    changed.extend_from_slice(&[b' '; 4096]);
    put(&*p.store, &envelope_key, &changed);
    assert_eq!(p.code(), "size-mismatch");
    p.store.delete(&k(&envelope_key)).unwrap();
    assert_eq!(p.code(), "missing-content");
    put(&*p.store, &envelope_key, &envelope);
    assert_eq!(p.code(), "ok");

    // the list of what refers to the image: what is not an index is no
    // list, and what it lists that is no signature is passed over
    let list = referrers_key(name, &p.image.digest);
    let listed = get(&*p.store, &list);
    put(&*p.store, &list, &manifest);
    let error = p
        .registry
        .verify(&p.reference, &p.trust(), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "invalid-manifest");
    let mut other = signature.clone();
    other.artifact_type = Some("application/spdx+json".to_string());
    let index =
        json!({"schemaVersion": 2, "mediaType": media_type::OCI_INDEX, "manifests": [other]});
    put(&*p.store, &list, index.to_string().as_bytes());
    assert_eq!(p.code(), "not-signed");
    // where the list is not there, the tag is what is read
    p.store.delete(&k(&list)).unwrap();
    assert_eq!(p.code(), "ok");
    p.store
        .delete(&k(&referrers_tag_key(name, &p.image.digest)))
        .unwrap();
    assert_eq!(p.code(), "not-signed");
    put(&*p.store, &list, &listed);
    assert_eq!(p.code(), "ok");

    // when the tag names another image, what was signed is not what it
    // names: an old signature does not follow the tag
    let (made, other) = single();
    p.registry
        .publish(&made.layout, Local::Named("app"), &p.reference)
        .unwrap();
    let error = p
        .registry
        .verify(&p.reference, &p.trust(), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "not-signed");
    // and a signature of the old image that is listed under the new one is
    // of something else
    common::signing::list(&*p.store, name, &other, &signature);
    assert_eq!(p.code(), "wrong-target");
}

#[test]
fn why_no_signature_holds_is_said_for_each() {
    let p = published();
    let name = p.reference.name();
    let theirs = Pki::new("other.example", Algorithm::EcdsaP256);
    let mut changed = Parts::of(&p.pki, &p.image);
    changed.signature[0] ^= 1;
    let first = attach(
        &*p.store,
        name,
        &p.image,
        &Parts::of(&theirs, &p.image).envelope(),
        false,
    );
    let second = attach(&*p.store, name, &p.image, &changed.envelope(), false);

    let error = p
        .registry
        .verify(&p.reference, &p.trust(), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "no-valid-signature");
    let Error::NoValidSignature(image, rejected) = &error else {
        panic!("{error}")
    };
    assert_eq!(*image, format!("{APP}@{}", p.image.digest));
    let why: Vec<(&Digest, &str)> = rejected
        .iter()
        .map(|one| (&one.digest, one.error.code()))
        .collect();
    assert_eq!(
        why,
        [
            (&first.digest, "wrong-publisher"),
            (&second.digest, "bad-signature")
        ]
    );
    let text = error.to_string();
    assert!(
        text.contains(first.digest.as_str()) && text.contains("other.example"),
        "{text}"
    );

    // one that holds among them is enough
    let good = attach(
        &*p.store,
        name,
        &p.image,
        &Parts::of(&p.pki, &p.image).envelope(),
        false,
    );
    let verified = p.registry.verify(&p.reference, &p.trust(), NOW).unwrap();
    assert_eq!(verified.signatures.len(), 1);
    assert_eq!(verified.signatures[0].digest, good.digest);
    assert_eq!(verified.rejected.len(), 2);
}

#[test]
fn two_signers_at_once_are_both_listed() {
    let (made, image, _) = multi();
    let store = Watched::new();
    let registry = Registry::new(Box::new(store.clone()));
    let reference = r("acme.com/tools/app:2.0");
    registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();
    let name = reference.name().clone();
    let pki = Pki::new("acme.com", Algorithm::EcdsaP256);
    let list = referrers_key(&name, &image.digest);
    let tag = referrers_tag_key(&name, &image.digest);

    // another signer lists its signature between this one's reading the
    // list and writing it: once where there was no list, and once where
    // there was one
    let mut theirs = Vec::new();
    for round in 0..2 {
        let envelope = Parts::of(&pki, &image).envelope();
        let (key, mut raced) = (list.clone(), false);
        let (their_name, their_image) = (name.clone(), image.clone());
        let listed = Arc::new(std::sync::Mutex::new(None));
        let seen = listed.clone();
        *store.before.lock().unwrap() = Some(Box::new(move |inner, written| {
            if written.as_str() == key && !std::mem::replace(&mut raced, true) {
                let entry = attach(inner, &their_name, &their_image, &envelope, false);
                *seen.lock().unwrap() = Some(entry);
            }
        }));
        let mine = registry.sign(&reference, &pki.signer(), SIGNED).unwrap();
        theirs.push(listed.lock().unwrap().clone().unwrap());
        theirs.push(mine);
        let found = registry.referrers(&name, &image.digest).unwrap();
        let digests = |entries: &[Descriptor]| -> Vec<Digest> {
            entries.iter().map(|entry| entry.digest.clone()).collect()
        };
        assert_eq!(digests(&found), digests(&theirs), "round {round}");
        // and the tag has what the list has
        assert_eq!(get(&store.inner, &list), get(&store.inner, &tag));
    }
    *store.before.lock().unwrap() = None;
    let trust = Trust::snapshot(pki.trust(NOW));
    let verified = registry.verify(&reference, &trust, NOW).unwrap();
    assert_eq!(verified.signatures.len(), 4);

    // a signer that loses every time gives up, and says so: its signature
    // is in the store, and is not listed
    let key = list.clone();
    let (their_name, their_image) = (name.clone(), image.clone());
    let envelope = Parts::of(&pki, &image).envelope();
    *store.before.lock().unwrap() = Some(Box::new(move |inner, written| {
        if written.as_str() == key {
            attach(inner, &their_name, &their_image, &envelope, false);
        }
    }));
    let error = registry
        .sign(&reference, &pki.signer(), SIGNED)
        .unwrap_err();
    assert_eq!(error.code(), "conflict");
    *store.before.lock().unwrap() = None;
    assert_eq!(
        registry.referrers(&name, &image.digest).unwrap().len(),
        4 + 10
    );
}

#[test]
fn a_signed_image_is_moved_through_a_layout_with_its_signatures() {
    let p = published();
    let name = p.reference.name();
    let first = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    let second = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();

    // pulled as it is, an image comes without what refers to it
    let plain = Layout::create(p.made.dir.path().join("plain")).unwrap();
    p.registry
        .pull(&p.reference, &Platforms::All, &plain)
        .unwrap();
    same_blobs(&p.made.layout, &plain);
    assert!(plain.referrers(&p.image.digest).unwrap().is_empty());
    let error = plain
        .verify_image(
            Local::Named("acme.com/tools/app:2.0"),
            name,
            &p.trust(),
            NOW,
        )
        .unwrap_err();
    assert_eq!(error.code(), "not-signed");

    // with them, each is in the layout and is listed in its index.json,
    // and is found again by what it refers to
    let mut options = PullOptions::default();
    options.referrers = true;
    let pulled = Layout::create(p.made.dir.path().join("pulled")).unwrap();
    let got = p
        .registry
        .pull_with(&p.reference, &pulled, &options)
        .unwrap();
    assert_eq!(got, p.image);
    let found = pulled.referrers(&p.image.digest).unwrap();
    assert_eq!(found, [first.clone(), second.clone()]);
    assert!(pulled.referrers(&first.digest).unwrap().is_empty());
    // the image's 8 blobs, and two manifests, two envelopes and the empty
    // configuration
    assert_eq!(common::blobs(&pulled).len(), 8 + 5);
    let index = pulled.index().unwrap();
    assert_eq!(index.len(), 3);
    assert_eq!(index[0].digest, first.digest);
    assert_eq!(index[2].digest, p.image.digest);
    assert!(pulled.find("acme.com/tools/app:2.0").unwrap().is_some());
    // pulled again, nothing is listed twice
    p.registry
        .pull_with(&p.reference, &pulled, &options)
        .unwrap();
    assert_eq!(pulled.index().unwrap().len(), 3);

    // it is verified on disk, with no store
    for what in [
        Local::Named("acme.com/tools/app:2.0"),
        Local::Digest(&p.image.digest),
    ] {
        let verified = pulled.verify_image(what, name, &p.trust(), NOW).unwrap();
        assert_eq!(verified.descriptor, p.image);
        assert_eq!(verified.signatures.len(), 2);
        assert_eq!(verified.signatures[0].by.name(), "images");
    }
    // by the name it has: under another publisher's name it is not signed
    // by that publisher
    let other = r("other.example/tools/app").name().clone();
    let error = pulled
        .verify_image(Local::Digest(&p.image.digest), &other, &p.trust(), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "wrong-publisher");
    let error = pulled
        .verify_image(Local::Named("absent"), name, &p.trust(), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "not-found");
    // an envelope that was changed where it lies is found out
    let document = pulled.document(&first.digest).unwrap();
    let envelope = &document.as_manifest().unwrap().layers[0];
    let path = pulled.blob_path(&envelope.digest);
    let bytes = std::fs::read(&path).unwrap();
    let mut changed = bytes.clone();
    changed[30] ^= 1;
    std::fs::write(&path, &changed).unwrap();
    let verified = pulled
        .verify_image(Local::Digest(&p.image.digest), name, &p.trust(), NOW)
        .unwrap();
    assert_eq!(verified.rejected[0].error.code(), "digest-mismatch");
    std::fs::write(&path, &bytes).unwrap();

    // published from the layout to another store, as it is and with what
    // refers to it
    let root = p.made.dir.path().join("store");
    let other = Registry::new(Box::new(FsStore::new(&root)));
    other
        .publish(&pulled, Local::Digest(&p.image.digest), &p.reference)
        .unwrap();
    let error = other.verify(&p.reference, &p.trust(), NOW).unwrap_err();
    assert_eq!(error.code(), "not-signed");
    let mut with = PublishOptions::default();
    with.referrers = true;
    other
        .publish_with(&pulled, Local::Digest(&p.image.digest), &p.reference, &with)
        .unwrap();
    let verified = other.verify(&p.reference, &p.trust(), NOW).unwrap();
    assert_eq!(verified.signatures.len(), 2);
    assert_eq!(
        other.referrers(name, &p.image.digest).unwrap(),
        [first, second]
    );
    let list = root.join(referrers_key(name, &p.image.digest));
    let tag = root.join(referrers_tag_key(name, &p.image.digest));
    assert_eq!(std::fs::read(list).unwrap(), std::fs::read(tag).unwrap());
    // and again, nothing is listed twice
    other
        .publish_with(&pulled, Local::Digest(&p.image.digest), &p.reference, &with)
        .unwrap();
    assert_eq!(other.referrers(name, &p.image.digest).unwrap().len(), 2);
}

#[test]
fn what_refers_to_an_image_is_pulled_within_the_limits_and_as_what_it_is() {
    let p = published();
    let name = p.reference.name();
    let signature = p
        .registry
        .sign(&p.reference, &p.pki.signer(), SIGNED)
        .unwrap();
    let mut options = PullOptions::default();
    options.referrers = true;
    options.limits = Limits::none();
    let mut at = 0;
    let mut pull = |options: &PullOptions| {
        at += 1;
        let into = Layout::create(p.made.dir.path().join(format!("pulled-{at}"))).unwrap();
        p.registry
            .pull_with(&p.reference, &into, options)
            .map(|_| into)
            .map_err(|error| error.code())
    };

    // 8 objects of the image, and 3 of the signature
    options.limits.objects = 10;
    assert_eq!(pull(&options).unwrap_err(), "too-large");
    options.limits.objects = 11;
    assert!(pull(&options).is_ok());

    // only what is expected is pulled
    options.expect = Some(signature.digest.clone());
    assert_eq!(pull(&options).unwrap_err(), "digest-mismatch");
    options.expect = Some(p.image.digest.clone());
    assert!(pull(&options).is_ok());

    // what is listed and does not refer to the image is not pulled as if it
    // did, and what is listed and is not there is missing
    options.limits = Limits::none();
    let (made, other) = single();
    p.registry
        .publish(
            &made.layout,
            Local::Digest(&other.digest),
            &r(&format!("{APP}@{}", other.digest)),
        )
        .unwrap();
    common::signing::list(&*p.store, name, &p.image, &other);
    assert_eq!(pull(&options).unwrap_err(), "invalid-manifest");
    p.unsign();
    let absent = Descriptor::new(media_type::OCI_MANIFEST, Digest::of(b"absent"), 6);
    common::signing::list(&*p.store, name, &p.image, &absent);
    assert_eq!(pull(&options).unwrap_err(), "missing-content");
    // without what refers to it, the image is pulled all the same
    options.referrers = false;
    assert!(pull(&options).is_ok());
}
