//! What the tests share: images that are made here, of small made-up
//! layers, and a store that says what was asked of it.

#![allow(dead_code)]

use ooci::ostore::{
    self, Got, MemoryStore, Meta, Object, ObjectKey, Prefix, Size, Source, Store, Tag, When, Wrote,
};
use ooci::{Descriptor, Digest, Layout, Platform, media_type};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

/// A key of a store.
pub fn k(text: &str) -> ObjectKey {
    text.parse().unwrap()
}

/// Bytes that stand for a layer: `len` of them, made from `seed`.
pub fn layer(seed: &str, len: usize) -> Vec<u8> {
    seed.bytes().cycle().take(len).collect()
}

/// Add `bytes` to `layout` as a blob, and give what names it.
pub fn blob(layout: &Layout, kind: &str, bytes: &[u8]) -> Descriptor {
    let digest = Digest::of(bytes);
    let size = layout.add_blob(&digest, &mut &bytes[..]).unwrap();
    assert_eq!(size, bytes.len() as u64);
    Descriptor::new(kind, digest, size)
}

/// Add an image for one platform to `layout`: a configuration, the layers
/// `layers`, and a manifest of them. Gives what names the manifest.
pub fn image(layout: &Layout, platform: &Platform, layers: &[Vec<u8>]) -> Descriptor {
    let config = json!({
        "architecture": platform.architecture,
        "os": platform.os,
        "rootfs": { "type": "layers", "diff_ids": [] },
    });
    let config = blob(
        layout,
        "application/vnd.oci.image.config.v1+json",
        &serde_json::to_vec(&config).unwrap(),
    );
    let layers: Vec<Descriptor> = layers
        .iter()
        .map(|bytes| blob(layout, "application/vnd.oci.image.layer.v1.tar", bytes))
        .collect();
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_MANIFEST,
        "config": config,
        "layers": layers,
    });
    layout
        .add_manifest(&serde_json::to_vec_pretty(&manifest).unwrap())
        .unwrap()
}

/// Add an index of `images`, each for its platform, to `layout`. Gives what
/// names the index.
pub fn index(layout: &Layout, images: &[(Descriptor, Platform)]) -> Descriptor {
    let manifests: Vec<Descriptor> = images
        .iter()
        .map(|(image, platform)| {
            let mut entry = image.clone();
            entry.platform = Some(platform.clone());
            entry
        })
        .collect();
    let index = json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_INDEX,
        "manifests": manifests,
        "annotations": { "org.example.made-by": "the tests" },
    });
    layout
        .add_manifest(&serde_json::to_vec_pretty(&index).unwrap())
        .unwrap()
}

pub fn arm64() -> Platform {
    Platform::new("linux", "arm64")
}

pub fn amd64() -> Platform {
    Platform::new("linux", "amd64")
}

/// A layout in a directory of its own, which is removed with it.
pub struct Made {
    pub dir: tempfile::TempDir,
    pub layout: Layout,
}

pub fn empty() -> Made {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::create(dir.path().join("layout")).unwrap();
    Made { dir, layout }
}

/// A layout with an image for one platform in it, named `app`: a
/// configuration and two layers.
pub fn single() -> (Made, Descriptor) {
    let made = empty();
    let layers = [layer("first layer ", 4000), layer("second layer ", 70_000)];
    let image = image(&made.layout, &arm64(), &layers);
    made.layout.set_ref("app", &image).unwrap();
    (made, image)
}

/// A layout with an index of two platforms in it, named `app`. The two
/// images have a layer in common. Gives what names the index, and the two
/// manifests: arm64's and amd64's.
pub fn multi() -> (Made, Descriptor, [Descriptor; 2]) {
    let made = empty();
    let shared = layer("a layer both have ", 9000);
    let arm = image(
        &made.layout,
        &arm64(),
        &[shared.clone(), layer("arm64 ", 5000)],
    );
    let amd = image(&made.layout, &amd64(), &[shared, layer("amd64 ", 6000)]);
    let index = index(
        &made.layout,
        &[(arm.clone(), arm64()), (amd.clone(), amd64())],
    );
    made.layout.set_ref("app", &index).unwrap();
    (made, index, [arm, amd])
}

/// The names of the files in the directory of a layout's blobs, in order.
pub fn blobs(layout: &Layout) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(layout.root().join("blobs/sha256"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// That two layouts hold the same blobs, byte for byte.
pub fn same_blobs(a: &Layout, b: &Layout) {
    assert_eq!(blobs(a), blobs(b));
    for name in blobs(a) {
        let path = |layout: &Layout| layout.root().join("blobs/sha256").join(&name);
        assert_eq!(
            std::fs::read(path(a)).unwrap(),
            std::fs::read(path(b)).unwrap(),
            "{name}"
        );
    }
}

/// What is done before a write on a condition is passed on: it is given the
/// store, and the key that is about to be written.
pub type Before = Box<dyn FnMut(&MemoryStore, &ObjectKey) + Send>;

/// A store in memory that says what was asked of it, and that can be made
/// to behave as a store does when another writes to it, or when a read
/// stops part of the way.
#[derive(Default)]
pub struct Watched {
    pub inner: Arc<MemoryStore>,
    /// The key of each write, in order.
    pub writes: Mutex<Vec<String>>,
    /// The key of each read, in order, and of each read from an offset as
    /// `key@offset`.
    pub reads: Mutex<Vec<String>>,
    /// What is done before each write on a condition.
    pub before: Mutex<Option<Before>>,
    /// The key of an object whose next read stops half way.
    pub cut: Mutex<Option<String>>,
    /// The key of an object that is sent with more after it than it has:
    /// 64 KiB at a time, a thousand times, or until no more is taken.
    pub flood: Mutex<Option<String>>,
    /// How many times more was offered after the end of that object.
    pub flooded: Mutex<u32>,
    /// Each copy the store made, as the key it was made from and the key
    /// it was made to.
    pub copies: Mutex<Vec<(String, String)>>,
}

impl Watched {
    pub fn new() -> Arc<Watched> {
        Arc::new(Watched::default())
    }

    pub fn written(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }

    pub fn read_keys(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }

    /// Forget what was asked.
    pub fn forget(&self) {
        self.writes.lock().unwrap().clear();
        self.reads.lock().unwrap().clear();
    }
}

impl Source for Watched {
    fn read(&self, key: &ObjectKey, to: &mut dyn Write) -> ostore::Result<bool> {
        self.reads.lock().unwrap().push(key.to_string());
        let cut = self.cut.lock().unwrap().take_if(|cut| *cut == key.as_str());
        if cut.is_some() {
            let mut all = Vec::new();
            self.inner.read(key, &mut all)?;
            to.write_all(&all[..all.len() / 2])?;
            return Err(std::io::Error::other("the connection was reset").into());
        }
        if self.flood.lock().unwrap().as_deref() == Some(key.as_str()) {
            self.inner.read(key, to)?;
            for _ in 0..1000 {
                *self.flooded.lock().unwrap() += 1;
                to.write_all(&[0; 64 * 1024])?;
            }
            return Ok(true);
        }
        self.inner.read(key, to)
    }

    fn read_from(&self, key: &ObjectKey, offset: u64, to: &mut dyn Write) -> ostore::Result<bool> {
        self.reads.lock().unwrap().push(format!("{key}@{offset}"));
        self.inner.read_from(key, offset, to)
    }

    fn read_versioned(
        &self,
        key: &ObjectKey,
        known: Option<&Tag>,
        to: &mut dyn Write,
    ) -> ostore::Result<Got> {
        self.inner.read_versioned(key, known, to)
    }

    fn size(&self, key: &ObjectKey) -> ostore::Result<Size> {
        self.inner.size(key)
    }

    fn media_type(&self, key: &ObjectKey) -> ostore::Result<Option<String>> {
        self.inner.media_type(key)
    }

    fn metadata(
        &self,
        key: &ObjectKey,
    ) -> ostore::Result<Option<std::collections::BTreeMap<String, String>>> {
        self.inner.metadata(key)
    }
}

impl Store for Watched {
    fn write(&self, key: &ObjectKey, from: &Path, meta: &Meta) -> ostore::Result<()> {
        self.writes.lock().unwrap().push(key.to_string());
        self.inner.write(key, from, meta)
    }

    fn write_if(
        &self,
        key: &ObjectKey,
        from: &Path,
        when: &When,
        meta: &Meta,
    ) -> ostore::Result<Wrote> {
        if let Some(before) = self.before.lock().unwrap().as_mut() {
            before(&self.inner, key);
        }
        let wrote = self.inner.write_if(key, from, when, meta)?;
        if wrote == Wrote::Written {
            self.writes.lock().unwrap().push(key.to_string());
        }
        Ok(wrote)
    }

    fn copy(&self, from: &ObjectKey, to: &ObjectKey) -> ostore::Result<bool> {
        let copied = self.inner.copy(from, to)?;
        if copied {
            let made = (from.to_string(), to.to_string());
            self.copies.lock().unwrap().push(made);
        }
        Ok(copied)
    }

    fn delete(&self, key: &ObjectKey) -> ostore::Result<()> {
        self.inner.delete(key)
    }

    fn list(&self, prefix: &Prefix) -> ostore::Result<Vec<Object>> {
        self.inner.list(prefix)
    }
}

/// Put `bytes` under `key` of `store`, with nothing said of them.
pub fn put(store: &dyn Store, key: &str, bytes: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("object");
    std::fs::write(&file, bytes).unwrap();
    store.write(&k(key), &file, &Meta::none()).unwrap();
}

/// The object under `key` of `store`.
pub fn get(store: &dyn Source, key: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    assert!(store.read(&k(key), &mut bytes).unwrap(), "{key}");
    bytes
}

/// The keys of every object of `store`, in order.
pub fn keys(store: &dyn Store) -> Vec<String> {
    let all = store.list(&Prefix::all()).unwrap();
    all.into_iter()
        .map(|object| object.key.to_string())
        .collect()
}

/// What signing is tested with: PKIs that are made here with opki, and
/// signatures that are written by hand, so that what reads them is not
/// checked against what wrote them alone.
pub mod signing {
    use super::{get, put};
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    use ooci::opki::{Algorithm, Certificate, Domain, DomainTrust, PrivateKey, SigningKey, ca};
    use ooci::ostore::{Size, Source, Store};
    use ooci::{Descriptor, Digest, Name, Signer, referrers_key};
    use serde_json::{Value, json};
    use time::{OffsetDateTime, macros::datetime};

    /// Certificates start here; signatures are made a day later; the
    /// verifier's clock is a day after that.
    pub const ISSUED: OffsetDateTime = datetime!(2026-06-01 00:00:00 UTC);
    pub const SIGNED: OffsetDateTime = datetime!(2026-06-02 00:00:00 UTC);
    pub const NOW: OffsetDateTime = datetime!(2026-06-03 00:00:00 UTC);

    /// A domain's PKI: a root, an issuer and a signer, with their keys. No
    /// key is written anywhere.
    pub struct Pki {
        pub domain: Domain,
        pub issuer_key: PrivateKey,
        pub signer_key: PrivateKey,
        pub root: Certificate,
        pub issuer: Certificate,
        pub signer: Certificate,
    }

    pub fn key(algorithm: Algorithm) -> PrivateKey {
        match algorithm {
            // 2048 bits keep the tests fast
            Algorithm::RsaSha256 => PrivateKey::generate_rsa(2048).unwrap(),
            other => PrivateKey::generate(other).unwrap(),
        }
    }

    /// A copy of a key, which is not copied otherwise.
    pub fn copy(key: &PrivateKey) -> PrivateKey {
        PrivateKey::from_pkcs8_der(key.to_pkcs8_der()).unwrap()
    }

    impl Pki {
        /// A PKI for `domain`, as the plan has one: an Ed25519 root and
        /// issuer, and a signer named `images` whose key is of `algorithm`.
        pub fn new(domain: &str, algorithm: Algorithm) -> Pki {
            let domain: Domain = domain.parse().unwrap();
            let (root_key, issuer_key) = (key(Algorithm::Ed25519), key(Algorithm::Ed25519));
            let p = |name: &str| ca::Params::named(name).not_before(ISSUED);
            let root = ca::root(&domain, &root_key, p("root")).unwrap();
            let issuer =
                ca::issuer(&root, &root_key, &issuer_key.public_key_der(), p("issuer")).unwrap();
            let signer_key = key(algorithm);
            let public = signer_key.public_key_der();
            let signer = ca::signer(&issuer, &issuer_key, &public, p("images")).unwrap();
            Pki {
                domain,
                issuer_key,
                signer_key,
                root,
                issuer,
                signer,
            }
        }

        /// Another signer of the same issuer, named `name`, whose
        /// certificate is valid from `from` for `validity`.
        pub fn another(
            &self,
            name: &str,
            from: OffsetDateTime,
            validity: time::Duration,
        ) -> (PrivateKey, Certificate) {
            let key = key(Algorithm::EcdsaP256);
            let params = ca::Params::named(name).not_before(from).validity(validity);
            let public = key.public_key_der();
            let certificate = ca::signer(&self.issuer, &self.issuer_key, &public, params).unwrap();
            (key, certificate)
        }

        pub fn chain(&self) -> Vec<Certificate> {
            vec![self.signer.clone(), self.issuer.clone(), self.root.clone()]
        }

        /// The chain of another signer of this PKI.
        pub fn chain_of(&self, signer: &Certificate) -> Vec<Certificate> {
            vec![signer.clone(), self.issuer.clone(), self.root.clone()]
        }

        /// The signer, to sign an image with.
        pub fn signer(&self) -> Signer {
            Signer::new(copy(&self.signer_key), self.chain()).unwrap()
        }

        /// A snapshot of the domain's trust as of `now`, with the whole
        /// chain in it.
        pub fn trust(&self, now: OffsetDateTime) -> DomainTrust {
            ooci::snapshot(&self.domain, self.chain(), now)
        }

        /// A snapshot with the root alone.
        pub fn roots(&self, now: OffsetDateTime) -> DomainTrust {
            ooci::snapshot(&self.domain, vec![self.root.clone()], now)
        }
    }

    /// The protected header of a signature that was made at `SIGNED`, as
    /// JSON.
    pub fn protected() -> Value {
        json!({
            "alg": "ES256",
            "crit": ["io.cncf.notary.signingScheme"],
            "cty": "application/vnd.cncf.notary.payload.v1+json",
            "io.cncf.notary.signingScheme": "notary.x509",
            "io.cncf.notary.signingTime": "2026-06-02T00:00:00Z",
        })
    }

    /// The payload of a signature of `image`, as JSON.
    pub fn payload(image: &Descriptor) -> Value {
        json!({ "targetArtifact": {
            "digest": image.digest,
            "mediaType": image.media_type,
            "size": image.size,
        }})
    }

    /// The certificates `chain` as the `x5c` of a header.
    pub fn x5c(chain: &[Certificate]) -> Value {
        let each = |certificate: &Certificate| STANDARD.encode(certificate.to_der());
        Value::from(chain.iter().map(each).collect::<Vec<_>>())
    }

    /// The parts of an envelope, before they are put together.
    pub struct Parts {
        /// The protected header, as it is before it is encoded.
        pub protected: String,
        /// The payload, as it is before it is encoded.
        pub payload: String,
        /// The header that is not signed, as JSON text.
        pub header: String,
        /// The signature.
        pub signature: Vec<u8>,
    }

    impl Parts {
        /// A signature by `key`, whose chain is `chain`, over the protected
        /// header `protected` and the payload `payload`, both as the text
        /// they are.
        pub fn signed(
            key: &PrivateKey,
            chain: &[Certificate],
            protected: &str,
            payload: &str,
        ) -> Parts {
            let input = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(protected),
                URL_SAFE_NO_PAD.encode(payload)
            );
            Parts {
                protected: protected.to_string(),
                payload: payload.to_string(),
                header: json!({ "x5c": x5c(chain) }).to_string(),
                signature: key.sign(input.as_bytes()).unwrap(),
            }
        }

        /// A signature of `image` by `pki`'s signer, as a signer makes one.
        pub fn of(pki: &Pki, image: &Descriptor) -> Parts {
            let (protected, payload) = (protected().to_string(), payload(image).to_string());
            Parts::signed(&pki.signer_key, &pki.chain(), &protected, &payload)
        }

        /// The envelope the parts make.
        pub fn envelope(&self) -> Vec<u8> {
            format!(
                r#"{{"payload":"{}","protected":"{}","header":{},"signature":"{}"}}"#,
                URL_SAFE_NO_PAD.encode(&self.payload),
                URL_SAFE_NO_PAD.encode(&self.protected),
                self.header,
                URL_SAFE_NO_PAD.encode(&self.signature)
            )
            .into_bytes()
        }
    }

    /// Write the envelope `envelope` to `store` as a signature of `image`,
    /// which is an image named `name`: its blobs, its manifest, and an
    /// entry in the list of what refers to the image. Gives what names the
    /// manifest. `legacy` writes the manifest as it was written before
    /// there was an `artifactType`, which is how `notation` 1.3 writes it.
    pub fn attach(
        store: &dyn Store,
        name: &Name,
        image: &Descriptor,
        envelope: &[u8],
        legacy: bool,
    ) -> Descriptor {
        let kind = "application/vnd.cncf.notary.signature";
        let empty = "application/vnd.oci.empty.v1+json";
        let blob = |bytes: &[u8]| {
            let digest = Digest::of(bytes);
            put(store, &format!("v2/{name}/blobs/{digest}"), bytes);
            digest
        };
        let mut manifest = json!({
            "schemaVersion": 2,
            "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "config": {
                "mediaType": if legacy { kind } else { empty },
                "digest": blob(b"{}"),
                "size": 2,
            },
            "layers": [{
                "mediaType": "application/jose+json",
                "digest": blob(envelope),
                "size": envelope.len(),
            }],
            "subject": {
                "mediaType": image.media_type,
                "digest": image.digest,
                "size": image.size,
            },
            "annotations": { "io.cncf.notary.x509chain.thumbprint#S256": "[]" },
        });
        if !legacy {
            manifest["artifactType"] = kind.into();
        }
        attach_manifest(store, name, image, manifest.to_string().as_bytes())
    }

    /// Write `manifest` to `store` under its digest, and list it as
    /// referring to `image`, as a signature.
    pub fn attach_manifest(
        store: &dyn Store,
        name: &Name,
        image: &Descriptor,
        manifest: &[u8],
    ) -> Descriptor {
        let digest = Digest::of(manifest);
        put(store, &format!("v2/{name}/manifests/{digest}"), manifest);
        let mut entry = Descriptor::new(
            "application/vnd.oci.image.manifest.v1+json",
            digest,
            manifest.len() as u64,
        );
        entry.artifact_type = Some("application/vnd.cncf.notary.signature".to_string());
        list(store, name, image, &entry);
        entry
    }

    /// Add `entry` to the list of what refers to `image` in `store`.
    pub fn list(store: &dyn Store, name: &Name, image: &Descriptor, entry: &Descriptor) {
        let key = referrers_key(name, &image.digest);
        let source: &dyn Source = store;
        let mut index = match store.size(&super::k(&key)).unwrap() {
            Size::Missing => json!({
                "schemaVersion": 2,
                "mediaType": "application/vnd.oci.image.index.v1+json",
                "manifests": [],
            }),
            _ => serde_json::from_slice(&get(source, &key)).unwrap(),
        };
        let entries = index["manifests"].as_array_mut().unwrap();
        entries.push(serde_json::to_value(entry).unwrap());
        put(store, &key, index.to_string().as_bytes());
    }

    /// A snapshot of `domain`'s trust that is made of `certificates`.
    pub fn trust_of(domain: &Domain, certificates: Vec<Certificate>) -> DomainTrust {
        ooci::snapshot(domain, certificates, NOW)
    }
}
