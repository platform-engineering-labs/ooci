//! A signature that the stock `notation` made is one that is verified here.
//!
//! `testdata/notation` holds what `notation` 1.3.2 wrote when it signed an
//! image `acme.com/tools/app:1.0` in a registry, with an opki signer: the
//! index that was signed, the signature's manifest and its envelope, the
//! list of what refers to the image, and the three certificates of the
//! signer's chain. The root and the issuer are Ed25519, and the signer,
//! `images`, is ECDSA P-256. No key is there.

mod common;

use common::put;
use ooci::opki::{Certificate, Domain};
use ooci::ostore::MemoryStore;
use ooci::{Digest, Envelope, Reference, Registry, Trust, media_type};
use std::sync::Arc;
use time::{Duration, OffsetDateTime, macros::datetime};

/// A time inside the validity of the certificates, a little after the image
/// was signed.
const NOW: OffsetDateTime = datetime!(2026-12-31 16:00:00 UTC);

fn file(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/notation")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn certificate(name: &str) -> Certificate {
    Certificate::from_pem(std::str::from_utf8(&file(name)).unwrap()).unwrap()
}

#[test]
fn a_signature_that_notation_made_is_verified() {
    let image = file("image.index.json");
    let manifest = file("signature.manifest.json");
    let envelope = file("signature.jws");
    let digest = Digest::of(&image);
    assert_eq!(
        digest.as_str(),
        "sha256:850f8d5ddea5167d5818f023fbbf809d9dcffc9d3c844e597e26b27b401ab7d5"
    );

    // the objects, under the keys they had in the registry
    let store = Arc::new(MemoryStore::new());
    let app = "v2/acme.com/tools/app";
    put(&*store, &format!("{app}/manifests/1.0"), &image);
    put(&*store, &format!("{app}/manifests/{digest}"), &image);
    put(
        &*store,
        &format!("{app}/manifests/{}", Digest::of(&manifest)),
        &manifest,
    );
    put(
        &*store,
        &format!("{app}/blobs/{}", Digest::of(&envelope)),
        &envelope,
    );
    put(
        &*store,
        &format!("{app}/referrers/{digest}"),
        &file("referrers.json"),
    );
    let registry = Registry::new(Box::new(store.clone()));
    let reference: Reference = "acme.com/tools/app:1.0".parse().unwrap();

    // against the publisher's root alone, as notation itself verified it,
    // and against the whole of the publisher's trust
    let acme: Domain = "acme.com".parse().unwrap();
    let (root, issuer, signer) = (
        certificate("root.cert.pem"),
        certificate("issuer.cert.pem"),
        certificate("images.cert.pem"),
    );
    let roots = ooci::snapshot(&acme, vec![root.clone()], NOW);
    let whole = ooci::snapshot(&acme, vec![root, issuer, signer.clone()], NOW);
    for trust in [Trust::roots(roots), Trust::snapshot(whole)] {
        let verified = registry.verify(&reference, &trust, NOW).unwrap();
        assert_eq!(verified.descriptor.digest, digest);
        assert_eq!(verified.descriptor.media_type, media_type::OCI_INDEX);
        assert_eq!(verified.descriptor.size, 9535);
        assert_eq!(verified.signatures.len(), 1);
        let signature = &verified.signatures[0];
        assert_eq!(signature.digest, Digest::of(&manifest));
        assert_eq!(signature.by.publisher, acme);
        assert_eq!(signature.by.name(), "images");
        assert_eq!(signature.by.signer, signer);
        // notation wrote the time with the offset of the machine it ran on
        assert_eq!(signature.by.signed_at, datetime!(2026-12-31 15:51:20 UTC));
        assert_eq!(signature.by.expiry, None);
    }

    // it is a signature of that publisher, and of no other
    let other: Domain = "other.example".parse().unwrap();
    let theirs = ooci::snapshot(&other, vec![certificate("root.cert.pem")], NOW);
    let error = registry
        .verify(&reference, &Trust::roots(theirs), NOW)
        .unwrap_err();
    assert_eq!(error.code(), "trust-domain-mismatch");
    // and one that was made after the clock of whoever verifies it is not
    // yet one
    let early = NOW - Duration::hours(1);
    let roots = ooci::snapshot(&acme, vec![certificate("root.cert.pem")], early);
    let error = registry
        .verify(&reference, &Trust::roots(roots), early)
        .unwrap_err();
    assert_eq!(error.code(), "signed-in-future");

    // what notation wrote, as it is read here
    let read = Envelope::parse(&envelope).unwrap();
    assert_eq!(read.chain().len(), 3);
    assert_eq!(read.chain()[0], signer.to_der());
    assert_eq!(read.expiry(), None);
    let listed = registry.referrers(reference.name(), &digest).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].digest, Digest::of(&manifest));
    assert_eq!(
        listed[0].artifact_type.as_deref(),
        Some("application/vnd.cncf.notary.signature")
    );
}
