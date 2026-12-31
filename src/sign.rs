//! Signing an image and verifying one.
//!
//! A signature is a Notary Project signature, kept beside the image as what
//! refers to it. Who may sign an image is its publisher: the first part of
//! its name is a domain, and a signature is held to that domain's trust as
//! opki has it.

use crate::{
    Descriptor, Digest, Document, Envelope, Error, Layout, Local, Name, Reference, Registry,
    Result, envelope, error::too_large, media_type,
};
use opki::{Algorithm, Certificate, Domain, DomainTrust, KeyId, SigningKey, VerifyPolicy};
use time::{Duration, OffsetDateTime};

/// The `artifactType` of a signature's manifest, and in what refers to an
/// image the kind of thing a signature is.
pub const SIGNATURE_ARTIFACT_TYPE: &str = "application/vnd.cncf.notary.signature";
/// The media type of the configuration of a manifest that has none: the two
/// bytes `{}`.
pub const EMPTY_MEDIA_TYPE: &str = "application/vnd.oci.empty.v1+json";
/// The annotation of a signature's manifest that has the SHA-256 of each
/// certificate of its chain.
pub const THUMBPRINTS: &str = "io.cncf.notary.x509chain.thumbprint#S256";
/// How many signatures of one image are looked at. With more than these, the
/// rest are passed over.
pub const SIGNATURES_MAX: usize = 50;

/// The certificates that `pem` holds, one after another, in the order they
/// are written.
///
/// # Errors
///
/// What opki gives for what is not a certificate of its profile.
pub fn certificates(pem: &str) -> Result<Vec<Certificate>> {
    const END: &str = "-----END CERTIFICATE-----";
    let mut found = Vec::new();
    let mut rest = pem;
    while let Some(at) = rest.find(END) {
        let (block, after) = rest.split_at(at + END.len());
        found.push(Certificate::from_pem(block.trim_start())?);
        rest = after;
    }
    match rest.trim().is_empty() {
        true => Ok(found),
        false => Ok(vec![Certificate::from_pem(rest.trim())?]),
    }
}

/// A snapshot of the trust of `domain` that is made of `certificates`: the
/// roots among them are the roots the domain lists. It is as of `now`, and
/// is good for five minutes from then.
///
/// This is for a caller that has a publisher's certificates as files. What a
/// publisher has in DNS is looked up with opki, which gives a snapshot of
/// its own.
pub fn snapshot(
    domain: &Domain,
    certificates: Vec<Certificate>,
    now: OffsetDateTime,
) -> DomainTrust {
    let roots = certificates
        .iter()
        .filter(|certificate| certificate.role() == opki::Role::Root)
        .map(Certificate::key_id)
        .collect();
    DomainTrust {
        domain: domain.clone(),
        authority: domain.clone(),
        roots,
        certs: certificates,
        fetched_at: now,
        expires_at: now + Duration::minutes(5),
    }
}

/// Who signs: an opki signer's key, and the chain of its certificate.
///
/// In an opki PKI directory the key is `signers/<name>.key.pem`, and the
/// chain is `signers/<name>.cert.pem`, the certificate of the issuer that
/// issued it under `issuers/`, and the root's under `roots/`.
pub struct Signer {
    key: Box<dyn SigningKey>,
    chain: Vec<Certificate>,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Signer({}, {})", self.domain(), self.chain[0].name())
    }
}

impl Signer {
    /// The signer whose key is `key` and whose chain is `chain`: its own
    /// certificate, its issuer's and the root's, in that order.
    ///
    /// # Errors
    ///
    /// - [`Error::UnsupportedKey`] for a key that is not ECDSA P-256: the
    ///   signature format has neither Ed25519 nor RSA PKCS #1 v1.5.
    /// - [`Error::InvalidSigner`] for a chain that is not a signer, its
    ///   issuer and its root, each issued by the next, or whose signer is
    ///   not the key's.
    pub fn new(key: impl SigningKey + 'static, chain: Vec<Certificate>) -> Result<Signer> {
        if key.algorithm() != Algorithm::EcdsaP256 {
            return Err(Error::UnsupportedKey(key.algorithm().to_string()));
        }
        let bad = |why: String| Err(Error::InvalidSigner(why));
        let [signer, issuer, root] = &chain[..] else {
            return bad("the chain is a signer, its issuer and its root".to_string());
        };
        if !signer.matches_key(&key) {
            return bad(format!(
                "the certificate {:?} is not the key's",
                signer.name()
            ));
        }
        if signer.role() != opki::Role::Leaf(opki::LeafProfile::Signer) {
            return bad(format!(
                "the certificate {:?} is not a signer's",
                signer.name()
            ));
        }
        for (child, parent) in [(signer, issuer), (issuer, root), (root, root)] {
            if let Err(error) = child.verify_issued_by(parent) {
                return bad(error.to_string());
            }
        }
        let key = Box::new(key);
        Ok(Signer { key, chain })
    }

    /// The signer whose key is the PKCS #8 PEM `key`, and whose chain is
    /// the certificates of the PEM `chain`: the signer's, its issuer's and
    /// the root's, one after another.
    ///
    /// # Errors
    ///
    /// As [`Signer::new`], and what opki gives for a key or a certificate
    /// that cannot be read.
    pub fn from_pem(key: &str, chain: &str) -> Result<Signer> {
        Signer::new(opki::PrivateKey::from_pkcs8_pem(key)?, certificates(chain)?)
    }

    /// The domain the signer signs for: the publisher of what it may sign.
    pub fn domain(&self) -> &Domain {
        self.chain[0].domain()
    }

    /// The signer's own certificate.
    pub fn certificate(&self) -> &Certificate {
        &self.chain[0]
    }

    pub(crate) fn key(&self) -> &dyn SigningKey {
        self.key.as_ref()
    }

    pub(crate) fn chain(&self) -> &[Certificate] {
        &self.chain
    }
}

/// When an image is signed, and until when what is signed is to be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SignOptions {
    /// When the signer says it signed.
    pub at: OffsetDateTime,
    /// When what is signed is no longer to be used. With none, it does not
    /// run out.
    pub expiry: Option<OffsetDateTime>,
}

impl SignOptions {
    /// Signed at `at`, with no time it runs out.
    pub fn at(at: OffsetDateTime) -> SignOptions {
        SignOptions { at, expiry: None }
    }

    /// The same, running out at `expiry`.
    pub fn expiry(mut self, expiry: OffsetDateTime) -> SignOptions {
        self.expiry = Some(expiry);
        self
    }
}

enum Kind {
    Snapshot(DomainTrust),
    Roots(DomainTrust),
    #[cfg(feature = "dns")]
    Lookup(Box<dyn opki::dns::Lookup>, tokio::runtime::Runtime),
}

/// What a publisher's signatures are held to: its trust, as opki has it.
///
/// No trust policy is written by hand, and no directory of trusted
/// certificates is read: the name of an image says whose signature is
/// wanted, and this says what that publisher's certificates are.
pub struct Trust {
    kind: Kind,
}

impl std::fmt::Debug for Trust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.kind {
            Kind::Snapshot(_) => "Trust(a snapshot)",
            Kind::Roots(_) => "Trust(roots)",
            #[cfg(feature = "dns")]
            Kind::Lookup(..) => "Trust(DNS)",
        })
    }
}

impl Trust {
    /// A snapshot of one publisher's trust, which is all that is looked at:
    /// nothing is fetched. The signer's chain is the one the snapshot has
    /// for the signer's key. A certificate that is not in the snapshot does
    /// not exist, so a signer whose certificate was withdrawn is refused.
    pub fn snapshot(trust: DomainTrust) -> Trust {
        let kind = Kind::Snapshot(trust);
        Trust { kind }
    }

    /// The roots of a snapshot, with the signer's and the issuer's
    /// certificates taken from the signature where the snapshot does not
    /// have them. This is what a tool that knows nothing of opki does with a
    /// publisher's roots, and it is weaker than a whole snapshot: a signer
    /// whose certificate was withdrawn is not found out. So every
    /// certificate of the chain must also be valid when the image is
    /// verified, and not only when it was signed.
    pub fn roots(trust: DomainTrust) -> Trust {
        let kind = Kind::Roots(trust);
        Trust { kind }
    }

    /// What each publisher has in DNS, read with the resolvers of the
    /// machine and validated with DNSSEC, each time an image is verified.
    ///
    /// # Errors
    ///
    /// What opki's resolver gives where it cannot be made.
    #[cfg(feature = "dns")]
    pub fn dns() -> Result<Trust> {
        let runtime = runtime()?;
        // the resolver is made where it will run
        let lookup = {
            let _inside = runtime.enter();
            opki::dns::Resolver::new()?
        };
        let kind = Kind::Lookup(Box::new(lookup), runtime);
        Ok(Trust { kind })
    }

    /// What each publisher has in DNS, read through `lookup`.
    #[cfg(feature = "dns")]
    pub fn lookup(lookup: impl opki::dns::Lookup + 'static) -> Result<Trust> {
        let kind = Kind::Lookup(Box::new(lookup), runtime()?);
        Ok(Trust { kind })
    }

    /// The snapshot a signature by the key `key_id` is held to, for
    /// `publisher`. `carried` is the certificates the signature has.
    fn chain_for(
        &self,
        publisher: &Domain,
        key_id: &KeyId,
        carried: &[Vec<u8>],
        now: OffsetDateTime,
    ) -> Result<DomainTrust> {
        #[cfg(not(feature = "dns"))]
        let _ = (publisher, key_id, now);
        match &self.kind {
            Kind::Snapshot(trust) => Ok(trust.clone()),
            Kind::Roots(trust) => {
                let mut trust = trust.clone();
                for der in carried {
                    // what is no certificate of opki's is no part of a chain
                    let Ok(certificate) = Certificate::from_der(der) else {
                        continue;
                    };
                    if trust.cert(&certificate.key_id()).is_none() {
                        trust.certs.push(certificate);
                    }
                }
                Ok(trust)
            }
            #[cfg(feature = "dns")]
            Kind::Lookup(lookup, runtime) => {
                let _ = carried;
                let found = opki::dns::resolve_chain(lookup.as_ref(), publisher, key_id, now);
                Ok(runtime.block_on(found)?)
            }
        }
    }
}

/// The runtime opki's resolver is driven on.
#[cfg(feature = "dns")]
fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

/// Who signed, as a signature that was verified says.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Signed {
    /// The publisher the signer is certified for: the domain of the image.
    pub publisher: Domain,
    /// The signer's certificate, as the publisher's trust has it.
    pub signer: Certificate,
    /// When the signer says it signed.
    pub signed_at: OffsetDateTime,
    /// When the signer says what it signed is no longer to be used.
    pub expiry: Option<OffsetDateTime>,
}

impl Signed {
    /// The name of the signer's certificate.
    pub fn name(&self) -> &str {
        self.signer.name()
    }

    /// The id of the signer's key.
    pub fn key_id(&self) -> KeyId {
        self.signer.key_id()
    }
}

/// A signature of an image that was verified.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Signature {
    /// The digest of the signature's manifest.
    pub digest: Digest,
    /// Who signed.
    pub by: Signed,
}

/// A signature of an image that was refused, and why.
#[derive(Debug)]
#[non_exhaustive]
pub struct Rejected {
    /// The digest of the signature's manifest.
    pub digest: Digest,
    pub error: Error,
}

/// An image that was verified: at least one signature of it is its
/// publisher's.
#[derive(Debug)]
#[non_exhaustive]
pub struct Verified {
    /// The name of the image.
    pub name: Name,
    /// What was verified: the manifest or the index, by its digest. A tag
    /// may name another tomorrow, so it is this that is to be pulled.
    pub descriptor: Descriptor,
    /// The signatures that hold, in the order they are listed.
    pub signatures: Vec<Signature>,
    /// The signatures that do not, each with why.
    pub rejected: Vec<Rejected>,
}

impl Verified {
    /// The reference to what was verified: the name with the digest, and
    /// not with a tag.
    pub fn reference(&self) -> Reference {
        Reference::by_digest(self.name.clone(), self.descriptor.digest.clone())
    }
}

/// Verify that the envelope `bytes` is a signature of `image`, which is an
/// image named `name`, by a signer of the name's publisher, as `trust` has
/// that publisher. `now` is the verifier's clock.
///
/// The steps, in order: the envelope is read; its first certificate says
/// which key signed, and must be an opki signer's of the publisher's domain;
/// the chain of that key is found in the publisher's trust and checked by
/// opki's rules, at the time the signer says it signed; the signature is
/// checked under the key of the signer that was found; and only then is the
/// payload read, which must name `image`. Last, a signature that has run out
/// is refused.
///
/// # Errors
///
/// - What [`Envelope::parse`] gives.
/// - [`Error::WrongPublisher`] where the signer's certificate is another
///   domain's.
/// - [`Error::Trust`] with opki's own error where the certificate is not one
///   of opki's, where the chain is not found or does not hold, where a
///   certificate was not valid when the signer says it signed, where that
///   is in the future, where the snapshot is stale, and where the signature
///   does not verify.
/// - [`Error::CertificateExpired`] with [`Trust::roots`], where a
///   certificate of the chain is no longer valid.
/// - [`Error::WrongTarget`] where what was signed is not `image`.
/// - [`Error::SignatureExpired`] where the signer said it runs out, and it
///   has.
pub fn verify_envelope(
    bytes: &[u8],
    image: &Descriptor,
    name: &Name,
    trust: &Trust,
    now: OffsetDateTime,
) -> Result<Signed> {
    let envelope = Envelope::parse(bytes)?;
    let publisher: Domain = name.publisher().parse()?;

    // The certificates in the envelope are not signed, and are not trusted.
    // The first says which key signed, and that is all it is used for.
    let carried = Certificate::from_der(&envelope.chain()[0])?;
    if carried.domain() != &publisher {
        return Err(Error::WrongPublisher {
            wanted: publisher.to_string(),
            found: carried.domain().to_string(),
        });
    }
    let key_id = carried.key_id();
    let snapshot = trust.chain_for(&publisher, &key_id, envelope.chain(), now)?;
    let policy = VerifyPolicy::at(now);
    let chain = opki::verify_chain(
        &key_id,
        envelope.signing_time(),
        &publisher,
        &snapshot,
        &policy,
    )?;
    if matches!(trust.kind, Kind::Roots(_)) {
        for certificate in [&chain.signer, &chain.issuer, &chain.root] {
            if !certificate.is_valid_at(now) {
                return Err(Error::CertificateExpired(certificate.name().to_string()));
            }
        }
    }

    // the algorithm the envelope says is the one the signer's key is of
    if chain.signer.algorithm() != Algorithm::EcdsaP256 {
        return Err(Error::Trust(opki::Error::AlgorithmMismatch {
            envelope: Algorithm::EcdsaP256,
            key: chain.signer.algorithm(),
        }));
    }
    chain
        .signer
        .verify_signature(envelope.signing_input(), envelope.signature())?;

    // what was signed, which is read now that it is known who signed it
    let target = envelope.target()?;
    let same = target.digest == image.digest
        && target.size == image.size
        && target.media_type == image.media_type;
    if !same {
        return Err(Error::WrongTarget {
            wanted: image.digest.to_string(),
            found: target.digest.to_string(),
        });
    }
    if let Some(expiry) = envelope.expiry().filter(|expiry| now >= *expiry) {
        return Err(Error::SignatureExpired(expiry.to_string()));
    }
    Ok(Signed {
        publisher,
        signer: chain.signer,
        signed_at: envelope.signing_time(),
        expiry: envelope.expiry(),
    })
}

/// Where the parts of an image and what refers to it are read from: a store
/// or a layout.
pub(crate) trait Content {
    /// What refers to the manifest or the index `digest`.
    fn referrers(&self, digest: &Digest) -> Result<Vec<Descriptor>>;
    /// The manifest that `entry` names, checked against its digest.
    fn manifest(&self, entry: &Descriptor) -> Result<Document>;
    /// The blob that `blob` names, which is no larger than an envelope may
    /// be, checked against its digest and its size.
    fn envelope(&self, blob: &Descriptor) -> Result<Vec<u8>>;
}

/// The layer of the signature manifest `document` that is its envelope, once
/// the manifest is seen to be a signature of `image`.
fn envelope_of<'a>(document: &'a Document, image: &Descriptor) -> Result<&'a Descriptor> {
    let what = || format!("the signature {}", document.digest());
    let bad = |why: &str| Error::InvalidManifest(what(), why.to_string());
    let manifest = document
        .as_manifest()
        .filter(|_| document.media_type() == media_type::OCI_MANIFEST)
        .ok_or_else(|| bad("it is not an OCI image manifest"))?;
    // as it is written now, with an artifactType, or as it was written
    // before there was one, with a configuration of that media type
    let kind = (
        manifest.artifact_type.as_deref(),
        manifest.config.media_type.as_str(),
    );
    if !matches!(
        kind,
        (Some(SIGNATURE_ARTIFACT_TYPE), EMPTY_MEDIA_TYPE) | (None, SIGNATURE_ARTIFACT_TYPE)
    ) {
        return Err(bad("it is not a Notary Project signature"));
    }
    let subject = manifest
        .subject
        .as_ref()
        .ok_or_else(|| bad("it has no subject"))?;
    let same = subject.digest == image.digest
        && subject.size == image.size
        && subject.media_type == image.media_type;
    if !same {
        return Err(Error::WrongTarget {
            wanted: image.digest.to_string(),
            found: subject.digest.to_string(),
        });
    }
    let [layer] = &manifest.layers[..] else {
        return Err(bad("it does not have exactly one layer"));
    };
    match layer.media_type.as_str() {
        envelope::ENVELOPE_MEDIA_TYPE => {}
        "application/cose" => {
            return Err(Error::UnsupportedSignature(
                "its envelope is COSE, and only JWS is verified".to_string(),
            ));
        }
        _ => return Err(bad("its layer is not a signature envelope")),
    }
    if layer.size > envelope::ENVELOPE_MAX {
        return Err(too_large(what(), envelope::ENVELOPE_MAX));
    }
    Ok(layer)
}

/// Verify the image `image`, named `name`, against the signatures that
/// `content` has for it.
pub(crate) fn verify_image(
    content: &dyn Content,
    name: &Name,
    image: &Descriptor,
    trust: &Trust,
    now: OffsetDateTime,
) -> Result<Verified> {
    let signatures: Vec<Descriptor> = content
        .referrers(&image.digest)?
        .into_iter()
        .filter(|entry| entry.artifact_type.as_deref() == Some(SIGNATURE_ARTIFACT_TYPE))
        .take(SIGNATURES_MAX)
        .collect();
    let image_text = format!("{name}@{}", image.digest);
    if signatures.is_empty() {
        return Err(Error::NotSigned(image_text));
    }
    let mut verified = Verified {
        name: name.clone(),
        descriptor: image.clone(),
        signatures: Vec::new(),
        rejected: Vec::new(),
    };
    for entry in signatures {
        let one = || -> Result<Signed> {
            let document = content.manifest(&entry)?;
            let layer = envelope_of(&document, image)?;
            let bytes = content.envelope(layer)?;
            verify_envelope(&bytes, image, name, trust, now)
        };
        let digest = entry.digest.clone();
        match one() {
            Ok(by) => verified.signatures.push(Signature { digest, by }),
            Err(error) => verified.rejected.push(Rejected { digest, error }),
        }
    }
    match verified.signatures.is_empty() {
        true => Err(Error::NoValidSignature(image_text, verified.rejected)),
        false => Ok(verified),
    }
}

/// The manifest of a signature of `image` whose envelope is `envelope`, by
/// `signer`, made at `at`.
fn signature_manifest(
    image: &Descriptor,
    envelope: &[u8],
    signer: &Signer,
    at: OffsetDateTime,
) -> Result<Vec<u8>> {
    let thumbprints = serde_json::to_string(&envelope::thumbprints(signer.chain()))
        .map_err(|error| Error::InvalidEnvelope(error.to_string()))?;
    let created = at
        .to_offset(time::UtcOffset::UTC)
        .replace_nanosecond(0)
        .ok()
        .and_then(|at| {
            at.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .ok_or_else(|| Error::InvalidEnvelope("the time of signing cannot be written".into()))?;
    let subject = Descriptor::new(&image.media_type, image.digest.clone(), image.size);
    let config = Descriptor::new(EMPTY_MEDIA_TYPE, Digest::of(b"{}"), 2);
    let layer = Descriptor::new(
        envelope::ENVELOPE_MEDIA_TYPE,
        Digest::of(envelope),
        envelope.len() as u64,
    );
    let text = |value: &Descriptor| serde_json::to_string(value).unwrap_or_default();
    // written out, so that the bytes are the same wherever they are made
    Ok(format!(
        concat!(
            r#"{{"schemaVersion":2,"mediaType":"{}","artifactType":"{}","config":{},"#,
            r#""layers":[{}],"subject":{},"annotations":{{"{}":{},"org.opencontainers.image.created":"{}"}}}}"#
        ),
        media_type::OCI_MANIFEST,
        SIGNATURE_ARTIFACT_TYPE,
        text(&config),
        text(&layer),
        text(&subject),
        THUMBPRINTS,
        serde_json::Value::String(thumbprints),
        created,
    )
    .into_bytes())
}

impl Registry {
    /// Sign the image that `reference` names in the store, with `signer`,
    /// who says it signed at `at`. See [`Registry::sign_with`].
    pub fn sign(
        &self,
        reference: &Reference,
        signer: &Signer,
        at: OffsetDateTime,
    ) -> Result<Descriptor> {
        self.sign_with(reference, signer, &SignOptions::at(at))
    }

    /// Sign the image that `reference` names in the store, with `signer`.
    ///
    /// The tag is read once, and what is signed is the manifest or the index
    /// it names then, by its digest. The signature is written as what refers
    /// to that digest: its envelope and its manifest under their digests,
    /// and then an entry in the list of what refers to the image, which is
    /// also under the tag `sha256-<hex>`. Signing again adds another
    /// signature, and leaves the first.
    ///
    /// Gives what names the signature's manifest.
    ///
    /// # Errors
    ///
    /// Nothing is written where one of these is given:
    ///
    /// - [`Error::ReadOnly`] for a registry that was opened to be read.
    /// - [`Error::NotFound`] where the store has no such image.
    /// - [`Error::WrongPublisher`] where the signer is not certified for
    ///   the publisher of the image: the first part of its name.
    /// - [`Error::InvalidSigner`] where a certificate of the signer's chain
    ///   is not valid at the time of signing.
    ///
    /// And [`Error::Conflict`] where the list of what refers to the image
    /// was changed by another writer ten times in a row: the signature is
    /// in the store, and is not listed.
    pub fn sign_with(
        &self,
        reference: &Reference,
        signer: &Signer,
        options: &SignOptions,
    ) -> Result<Descriptor> {
        let store = self.store()?;
        let name = reference.name();
        if signer.domain().as_str() != name.publisher() {
            return Err(Error::WrongPublisher {
                wanted: name.publisher().to_string(),
                found: signer.domain().to_string(),
            });
        }
        if let Some(stale) = signer
            .chain()
            .iter()
            .find(|certificate| !certificate.is_valid_at(options.at))
        {
            return Err(Error::InvalidSigner(format!(
                "the certificate {:?} is not valid at the time of signing",
                stale.name()
            )));
        }
        let image = self.named(reference)?.descriptor().clone();
        let envelope = envelope::sign(&image, signer, options.at, options.expiry)?;
        let manifest = signature_manifest(&image, &envelope, signer, options.at)?;
        let document = Document::parse(manifest)?;
        self.send_blob(store, name, b"{}")?;
        self.send_blob(store, name, &envelope)?;
        self.send_document(store, name, &document)?;
        let entry = referring(&document);
        self.refer(store, name, &image.digest, &entry)?;
        Ok(entry)
    }

    /// Verify the image that `reference` names: that a signature of it is
    /// by a signer of its publisher, as `trust` has that publisher. `now` is
    /// the verifier's clock.
    ///
    /// The tag is read once, and what is verified is the manifest or the
    /// index it names then, by its digest: [`Verified::descriptor`]. A tag
    /// may name another later, so what is pulled afterwards is
    /// [`Verified::reference`], or the tag with that digest as what
    /// [`PullOptions::expect`](crate::PullOptions) says it must be.
    ///
    /// One signature that holds is enough, and those that do not are given
    /// with it. Signatures of other kinds than the Notary Project's are
    /// passed over.
    ///
    /// # Errors
    ///
    /// - What [`Registry::resolve`] gives.
    /// - [`Error::NotSigned`] where nothing that refers to the image is a
    ///   signature.
    /// - [`Error::NoValidSignature`] where there are signatures and none
    ///   holds, with why each does not: see [`verify_envelope`]. Its code is
    ///   the code of that reason where there is one reason, and
    ///   `no-valid-signature` where they differ.
    pub fn verify(
        &self,
        reference: &Reference,
        trust: &Trust,
        now: OffsetDateTime,
    ) -> Result<Verified> {
        let image = self.named(reference)?.descriptor().clone();
        let content = self.content(reference.name());
        verify_image(&content, reference.name(), &image, trust, now)
    }
}

impl Layout {
    /// Verify the image `what` of the layout, as [`Registry::verify`] does
    /// for one in a store: against the signatures the layout has for it,
    /// with no store. `name` is the name of the image, which says who its
    /// publisher is: a layout does not.
    ///
    /// # Errors
    ///
    /// As [`Registry::verify`], and [`Error::NotFound`] where the layout
    /// has no image `what`.
    pub fn verify_image(
        &self,
        what: Local<'_>,
        name: &Name,
        trust: &Trust,
        now: OffsetDateTime,
    ) -> Result<Verified> {
        let digest = match what {
            Local::Digest(digest) => digest.clone(),
            Local::Named(named) => match self.find(named)? {
                Some(entry) => entry.digest,
                None => {
                    let within = self.root().display();
                    return Err(Error::NotFound(format!("{named:?} in {within}")));
                }
            },
        };
        let image = self.document(&digest)?.descriptor().clone();
        verify_image(self, name, &image, trust, now)
    }
}

/// What is said of the manifest or the index `document` in a list of what
/// refers to its subject: what names it, with its kind and its annotations.
pub(crate) fn referring(document: &Document) -> Descriptor {
    let mut entry = document.descriptor().clone();
    match document.body() {
        crate::Body::Manifest(manifest) => {
            // a manifest with no artifactType is of the kind its
            // configuration is
            let kind = manifest.artifact_type.clone();
            entry.artifact_type = kind.or_else(|| Some(manifest.config.media_type.clone()));
            entry.annotations = manifest.annotations.clone();
        }
        crate::Body::Index(index) => {
            entry.artifact_type = index.artifact_type.clone();
            entry.annotations = index.annotations.clone();
        }
    }
    entry
}
