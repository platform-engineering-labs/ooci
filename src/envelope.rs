//! The envelope of a Notary Project signature: a JWS in the flattened JSON
//! serialization, with one signature.
//!
//! What is here reads an envelope and writes one. It decides nothing about
//! who may sign: that is in `sign`.

use crate::{Descriptor, Digest, Error, Result, Signer};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use opki::Certificate;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::{collections::BTreeMap, fmt};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

/// The media type of what a signature signs: its payload.
pub const PAYLOAD_MEDIA_TYPE: &str = "application/vnd.cncf.notary.payload.v1+json";
/// The media type of an envelope, as the layer of a signature's manifest.
pub const ENVELOPE_MEDIA_TYPE: &str = "application/jose+json";
/// The most bytes of an envelope that are taken into memory: 1 MiB.
pub const ENVELOPE_MAX: u64 = 1024 * 1024;

const ALG: &str = "alg";
const CTY: &str = "cty";
const CRIT: &str = "crit";
const SCHEME: &str = "io.cncf.notary.signingScheme";
const SIGNING_TIME: &str = "io.cncf.notary.signingTime";
const AUTHENTIC_SIGNING_TIME: &str = "io.cncf.notary.authenticSigningTime";
const EXPIRY: &str = "io.cncf.notary.expiry";
const X5C: &str = "x5c";
const TIMESTAMP: &str = "io.cncf.notary.timestampSignature";
const SIGNING_AGENT: &str = "io.cncf.notary.signingAgent";

/// JSON as it is read here: an object whose name is written twice is not
/// taken, however deep it is, so that an envelope is to everybody what it is
/// here.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool,
    Number(Option<u64>),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Json, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = Json;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON")
            }

            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }

            fn visit_bool<E>(self, _: bool) -> Result<Json, E> {
                Ok(Json::Bool)
            }

            fn visit_u64<E>(self, number: u64) -> Result<Json, E> {
                Ok(Json::Number(Some(number)))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Json, E> {
                Ok(Json::Number(None))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Json, E> {
                Ok(Json::Number(None))
            }

            fn visit_str<E>(self, text: &str) -> Result<Json, E> {
                Ok(Json::String(text.to_string()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Json, A::Error> {
                let mut array = Vec::new();
                while let Some(item) = items.next_element()? {
                    array.push(item);
                }
                Ok(Json::Array(array))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Json, A::Error> {
                let mut object = BTreeMap::new();
                while let Some((name, value)) = fields.next_entry::<String, Json>()? {
                    if object.insert(name.clone(), value).is_some() {
                        return Err(de::Error::custom(format!("{name:?} is written twice")));
                    }
                }
                Ok(Json::Object(object))
            }
        }

        from.deserialize_any(Read)
    }
}

fn bad(why: impl Into<String>) -> Error {
    Error::InvalidEnvelope(why.into())
}

fn unsupported(why: impl Into<String>) -> Error {
    Error::UnsupportedSignature(why.into())
}

/// The JSON object that `bytes` are, of `what`.
fn object(what: &str, bytes: &[u8]) -> Result<BTreeMap<String, Json>> {
    match serde_json::from_slice(bytes) {
        Ok(Json::Object(object)) => Ok(object),
        Ok(_) => Err(bad(format!("{what} is not a JSON object"))),
        Err(error) => Err(bad(format!("{what} is not JSON: {error}"))),
    }
}

/// The string `name` of `object`, which is `what`.
fn string<'a>(what: &str, object: &'a BTreeMap<String, Json>, name: &str) -> Result<&'a str> {
    match object.get(name) {
        Some(Json::String(text)) => Ok(text),
        Some(_) => Err(bad(format!("{name} of {what} is not a string"))),
        None => Err(bad(format!("{what} has no {name}"))),
    }
}

/// What `text` is as base64url with no padding, and nothing else in it.
fn base64url(what: &str, text: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|error| bad(format!("{what} is not base64url: {error}")))
}

/// The time that `name` of the protected header says.
fn time(header: &BTreeMap<String, Json>, name: &str) -> Result<OffsetDateTime> {
    let text = string("the protected header", header, name)?;
    OffsetDateTime::parse(text, &Rfc3339).map_err(|_| bad(format!("{name} is not a time")))
}

/// A time as a signature has it: RFC 3339, in UTC, to the second.
fn written(at: OffsetDateTime) -> Result<String> {
    let at = at.to_offset(UtcOffset::UTC).replace_nanosecond(0);
    at.map_err(|error| bad(error.to_string()))?
        .format(&Rfc3339)
        .map_err(|error| bad(error.to_string()))
}

/// An envelope that was read, and is written as it should be. Nothing in it
/// is trusted yet: whether the signature is one, and whose, is not known.
#[derive(Clone, Debug)]
pub struct Envelope {
    /// What the signature is over: the protected header and the payload as
    /// they are in the envelope, with `.` between them.
    signing_input: Vec<u8>,
    payload: Vec<u8>,
    signature: Vec<u8>,
    signing_time: OffsetDateTime,
    expiry: Option<OffsetDateTime>,
    /// The certificates the envelope carries, the signer's first, as DER.
    chain: Vec<Vec<u8>>,
}

impl Envelope {
    /// Read an envelope.
    ///
    /// # Errors
    ///
    /// - [`Error::TooLarge`] for more than [`ENVELOPE_MAX`] bytes.
    /// - [`Error::InvalidEnvelope`] for what is not an envelope as the
    ///   Notary Project's JWS envelope is written: what is not a JSON object
    ///   of `payload`, `protected`, `header` and `signature` and nothing
    ///   else; a name that is written twice; base64url that is padded or is
    ///   not written the one way there is; a protected header without what
    ///   it must have, or with a `crit` that is not what one must be; an
    ///   `alg` that no signature may have; a signature that is not 64 bytes.
    /// - [`Error::UnsupportedSignature`] for an envelope that is one, of a
    ///   kind that is not verified here: an `alg` other than `ES256`, the
    ///   signing scheme `notary.x509.signingAuthority`, a timestamp from a
    ///   timestamping authority, a payload of another kind, or a critical
    ///   header that is not known.
    pub fn parse(bytes: &[u8]) -> Result<Envelope> {
        if bytes.len() as u64 > ENVELOPE_MAX {
            return Err(crate::error::too_large("the envelope", ENVELOPE_MAX));
        }
        let envelope = object("the envelope", bytes)?;
        if let Some(other) = envelope
            .keys()
            .find(|name| !["payload", "protected", "header", "signature"].contains(&name.as_str()))
        {
            return Err(bad(format!(
                "the envelope has {other:?}, which is no part of one"
            )));
        }
        let payload_text = string("the envelope", &envelope, "payload")?;
        let protected_text = string("the envelope", &envelope, "protected")?;
        let signature = base64url(
            "the signature",
            string("the envelope", &envelope, "signature")?,
        )?;
        let payload = base64url("the payload", payload_text)?;
        let protected = base64url("the protected header", protected_text)?;
        let protected = object("the protected header", &protected)?;

        // which algorithm: the one there is here, one the specification has
        // and this does not, or one no signature may have
        match string("the protected header", &protected, ALG)? {
            "ES256" => {}
            other @ ("PS256" | "PS384" | "PS512" | "ES384" | "ES512") => {
                return Err(unsupported(format!(
                    "its algorithm is {other}, and only ES256 is verified"
                )));
            }
            other => {
                return Err(bad(format!(
                    "{other:?} is not an algorithm a signature may have"
                )));
            }
        }
        match string("the protected header", &protected, CTY)? {
            PAYLOAD_MEDIA_TYPE => {}
            other => return Err(unsupported(format!("its payload is {other:?}"))),
        }

        // what is critical: named once, present, not a header of JWS's own,
        // and understood
        let Some(Json::Array(crit)) = protected.get(CRIT) else {
            return Err(bad("the protected header has no crit that is an array"));
        };
        let mut critical: Vec<&str> = Vec::new();
        for name in crit {
            let Json::String(name) = name else {
                return Err(bad("crit names something that is not a string"));
            };
            if [ALG, CTY, CRIT].contains(&name.as_str()) || critical.contains(&name.as_str()) {
                return Err(bad(format!("crit must not name {name:?}, or not twice")));
            }
            if !protected.contains_key(name) {
                return Err(bad(format!(
                    "crit names {name:?}, which the header does not have"
                )));
            }
            critical.push(name);
        }
        if !critical.contains(&SCHEME) {
            return Err(bad(format!("crit does not name {SCHEME}")));
        }
        if let Some(unknown) = critical
            .iter()
            .find(|name| ![SCHEME, EXPIRY, AUTHENTIC_SIGNING_TIME].contains(name))
        {
            return Err(unsupported(format!(
                "{unknown:?} is critical, and is not known"
            )));
        }
        for name in [EXPIRY, AUTHENTIC_SIGNING_TIME] {
            if protected.contains_key(name) && !critical.contains(&name) {
                return Err(bad(format!("{name} is there, and crit does not name it")));
            }
        }

        match string("the protected header", &protected, SCHEME)? {
            "notary.x509" => {}
            "notary.x509.signingAuthority" => {
                return Err(unsupported(
                    "its signing scheme is notary.x509.signingAuthority",
                ));
            }
            other => return Err(bad(format!("{other:?} is not a signing scheme"))),
        }
        if protected.contains_key(AUTHENTIC_SIGNING_TIME) {
            return Err(bad(format!(
                "{AUTHENTIC_SIGNING_TIME} is not of the scheme notary.x509"
            )));
        }
        let signing_time = time(&protected, SIGNING_TIME)?;
        let expiry = match protected.contains_key(EXPIRY) {
            true => Some(time(&protected, EXPIRY)?),
            false => None,
        };

        // what is not signed: the certificates, and nothing else that is used
        let Some(Json::Object(header)) = envelope.get("header") else {
            return Err(bad("the envelope has no header that is an object"));
        };
        if header.contains_key(TIMESTAMP) {
            return Err(unsupported(
                "it has a timestamp of a timestamping authority",
            ));
        }
        let Some(Json::Array(x5c)) = header.get(X5C) else {
            return Err(bad("the header has no x5c that is an array"));
        };
        let mut chain = Vec::new();
        for certificate in x5c {
            let Json::String(text) = certificate else {
                return Err(bad("x5c has something that is not a string"));
            };
            let der = STANDARD
                .decode(text)
                .map_err(|error| bad(format!("a certificate of x5c is not base64: {error}")))?;
            chain.push(der);
        }
        if chain.is_empty() {
            return Err(bad("x5c has no certificate"));
        }
        if signature.len() != 64 {
            return Err(bad("the signature is not the 64 bytes one of ES256 is"));
        }
        Ok(Envelope {
            signing_input: format!("{protected_text}.{payload_text}").into_bytes(),
            payload,
            signature,
            signing_time,
            expiry,
            chain,
        })
    }

    /// What the signature is over.
    pub(crate) fn signing_input(&self) -> &[u8] {
        &self.signing_input
    }

    /// The signature: `r` and `s`, 32 bytes each.
    pub(crate) fn signature(&self) -> &[u8] {
        &self.signature
    }

    /// When the signer says it signed. Nothing vouches for it but the
    /// signer.
    pub fn signing_time(&self) -> OffsetDateTime {
        self.signing_time
    }

    /// When the signer says what it signed is no longer to be used, if it
    /// says so.
    pub fn expiry(&self) -> Option<OffsetDateTime> {
        self.expiry
    }

    /// The certificates the envelope carries, the signer's first, each as
    /// DER. They are not signed, and are not trusted for being there.
    pub fn chain(&self) -> &[Vec<u8>] {
        &self.chain
    }

    /// What the payload says was signed. It is read only once the signature
    /// has been found to be one.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidEnvelope`] for a payload that is not a JSON object
    /// with a `targetArtifact` that has a `mediaType`, a SHA-256 `digest`
    /// and a `size`.
    pub(crate) fn target(&self) -> Result<Descriptor> {
        let payload = object("the payload", &self.payload)?;
        let Some(Json::Object(target)) = payload.get("targetArtifact") else {
            return Err(bad("the payload has no targetArtifact that is an object"));
        };
        let media_type = string("targetArtifact", target, "mediaType")?;
        let digest = string("targetArtifact", target, "digest")?;
        let digest = Digest::new(digest)
            .map_err(|error| bad(format!("the digest of targetArtifact: {error}")))?;
        let Some(Json::Number(Some(size))) = target.get("size") else {
            return Err(bad("targetArtifact has no size that is a whole number"));
        };
        Ok(Descriptor::new(media_type, digest, *size))
    }
}

/// The SHA-256 of each certificate of `chain`, as lower case hexadecimal
/// digits: what a signature's manifest says of its chain.
pub(crate) fn thumbprints(chain: &[Certificate]) -> Vec<String> {
    let hex = |certificate: &Certificate| Digest::of(certificate.to_der()).hex().to_string();
    chain.iter().map(hex).collect()
}

/// Sign `target` with `signer`, and give the envelope. The signer says it
/// signed at `at`, and with `expiry` that what it signed is not to be used
/// from then on.
///
/// Nothing is asked here of who the signer is, or of whether its
/// certificates are valid at `at`: [`Registry::sign`](crate::Registry::sign)
/// asks both before it signs.
///
/// # Errors
///
/// What the key gives where it cannot sign.
pub fn sign(
    target: &Descriptor,
    signer: &Signer,
    at: OffsetDateTime,
    expiry: Option<OffsetDateTime>,
) -> Result<Vec<u8>> {
    let payload = serde_json::json!({
        "targetArtifact": {
            "mediaType": target.media_type,
            "digest": target.digest,
            "size": target.size,
        }
    });
    let mut protected = serde_json::json!({
        ALG: "ES256",
        CTY: PAYLOAD_MEDIA_TYPE,
        CRIT: [SCHEME],
        SCHEME: "notary.x509",
        SIGNING_TIME: written(at)?,
    });
    if let Some(expiry) = expiry {
        protected[EXPIRY] = written(expiry)?.into();
        protected[CRIT] = serde_json::json!([SCHEME, EXPIRY]);
    }
    let payload = URL_SAFE_NO_PAD.encode(payload.to_string());
    let protected = URL_SAFE_NO_PAD.encode(protected.to_string());
    let signature = signer
        .key()
        .sign(format!("{protected}.{payload}").as_bytes())?;
    let x5c: Vec<String> = signer
        .chain()
        .iter()
        .map(|certificate| STANDARD.encode(certificate.to_der()))
        .collect();
    // written in this order, as the specification writes one
    let header = serde_json::json!({
        X5C: x5c,
        SIGNING_AGENT: concat!("ooci/", env!("CARGO_PKG_VERSION")),
    });
    Ok(format!(
        r#"{{"payload":"{payload}","protected":"{protected}","header":{header},"signature":"{}"}}"#,
        URL_SAFE_NO_PAD.encode(signature)
    )
    .into_bytes())
}
