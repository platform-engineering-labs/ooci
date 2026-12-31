//! What an image is called, and what one version of it is asked for by.

use crate::{Digest, Error, Result};
use std::{fmt, str::FromStr};

/// The longest a name may be, in bytes: the limit OCI clients hold a name
/// to.
const NAME_MAX: usize = 255;

/// The tag a name alone means.
const LATEST: &str = "latest";

/// Whether `text` is a part of the path of an OCI repository: lower case
/// letters and digits, with `.`, `_`, `__` or a run of `-` between them.
fn component(text: &str) -> bool {
    let bytes = text.as_bytes();
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let mut at = 0;
    loop {
        let from = at;
        while at < bytes.len() && word(bytes[at]) {
            at += 1;
        }
        if at == from {
            return false;
        }
        if at == bytes.len() {
            return true;
        }
        let from = at;
        while at < bytes.len() && !word(bytes[at]) {
            at += 1;
        }
        let between = &bytes[from..at];
        if !matches!(between, b"." | b"_" | b"__") && !between.iter().all(|byte| *byte == b'-') {
            return false;
        }
    }
}

/// Why `text` is not the name of a domain as it is written when it is
/// normalised, or nothing if it is one: labels of lower case letters, digits
/// and hyphens with `.` between them, each of 1 to 63 bytes and with no
/// hyphen at either end, and 253 bytes at most in all.
fn not_a_domain(text: &str) -> Option<&'static str> {
    if text.len() > 253 {
        return Some("the publisher is longer than 253 bytes");
    }
    for label in text.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Some("a label of the publisher's domain is 1 to 63 bytes");
        }
        let lower = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
        if !label.bytes().all(lower) {
            return Some("the publisher's domain is lower case letters, digits, hyphens and dots");
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Some("a label of the publisher's domain does not begin or end with a hyphen");
        }
    }
    None
}

/// The name of an image: `publisher/repo/image`, as `acme.com/tools/app`.
///
/// It has exactly three parts. The publisher is the name of a domain, as it
/// is written when it is normalised: lower case, with no dot at its end.
/// Each part is also a part of the path of an OCI repository, so that the
/// name is one any OCI client takes, and the whole is 255 bytes at most.
/// Nothing is normalised here: what is not written so is not a name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    /// # Errors
    ///
    /// [`Error::InvalidName`] for what is not a name.
    pub fn new(text: &str) -> Result<Name> {
        let bad = |why| Err(Error::InvalidName(text.to_string(), why));
        if text.len() > NAME_MAX {
            return bad("it is longer than 255 bytes");
        }
        let parts: Vec<&str> = text.split('/').collect();
        let [publisher, repo, image] = parts[..] else {
            return bad("a name is publisher/repo/image");
        };
        if publisher.is_empty() || repo.is_empty() || image.is_empty() {
            return bad("a part of it is empty");
        }
        if let Some(why) = not_a_domain(publisher) {
            return bad(why);
        }
        if ![publisher, repo, image].into_iter().all(component) {
            return bad(
                "a part is lower case letters and digits, with `.`, `_`, `__` or hyphens between them",
            );
        }
        Ok(Name(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The domain of whoever publishes the image.
    pub fn publisher(&self) -> &str {
        self.0.split('/').next().unwrap_or_default()
    }

    /// The repository of the publisher's that the image is in.
    pub fn repo(&self) -> &str {
        self.0.split('/').nth(1).unwrap_or_default()
    }

    /// The image's own name.
    pub fn image(&self) -> &str {
        self.0.split('/').nth(2).unwrap_or_default()
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Name {
    type Err = Error;

    fn from_str(text: &str) -> Result<Name> {
        Name::new(text)
    }
}

/// A tag: a name for one version of an image, which may be given to another
/// version later. A letter, a digit or `_`, and then up to 127 more of
/// letters, digits, `_`, `.` and `-`.
///
/// A tag of the form `sha256-` and 64 lower case hexadecimal digits, with
/// nothing after them or with `.` and anything, is kept for what refers to
/// an image, such as a signature, and is not a tag.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag(String);

impl Tag {
    /// # Errors
    ///
    /// [`Error::InvalidTag`] for what is not written as a tag is, and
    /// [`Error::ReservedTag`] for one that is kept for what refers to an
    /// image.
    pub fn new(text: &str) -> Result<Tag> {
        let bytes = text.as_bytes();
        let first = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        let written = (1..=128).contains(&bytes.len())
            && first(bytes[0])
            && bytes
                .iter()
                .all(|byte| first(*byte) || b".-".contains(byte));
        if !written {
            return Err(Error::InvalidTag(text.to_string()));
        }
        if reserved(text) {
            return Err(Error::ReservedTag(text.to_string()));
        }
        Ok(Tag(text.to_string()))
    }

    /// The tag a name alone means: `latest`.
    pub fn latest() -> Tag {
        Tag(LATEST.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether a tag is one that is kept for what refers to an image: `sha256-`
/// and the 64 digits of the image's digest, and then nothing, or `.` and
/// anything, as `sha256-<hex>.sig`.
fn reserved(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix("sha256-") else {
        return false;
    };
    let (Some(hex), Some(after)) = (rest.get(..64), rest.get(64..)) else {
        return false;
    };
    Digest::new(&format!("sha256:{hex}")).is_ok() && (after.is_empty() || after.starts_with('.'))
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Tag {
    type Err = Error;

    fn from_str(text: &str) -> Result<Tag> {
        Tag::new(text)
    }
}

/// Which version of an image a reference asks for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pointer {
    /// The version that has this tag now.
    Tag(Tag),
    /// The version whose manifest or index has this digest.
    Digest(Digest),
}

/// A reference to one version of an image: a name with a tag,
/// `acme.com/tools/app:1.2.0`, or with a digest,
/// `acme.com/tools/app@sha256:…`. A name alone means the tag `latest`, and
/// is written back with it. A tag and a digest together are not taken.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Reference {
    name: Name,
    pointer: Pointer,
}

impl Reference {
    /// # Errors
    ///
    /// What [`Name::new`] gives for the name, and what [`Tag::new`] or
    /// [`Digest::new`] gives for what follows it.
    pub fn new(text: &str) -> Result<Reference> {
        if let Some((name, digest)) = text.split_once('@') {
            let name = Name::new(name)?;
            return Ok(Reference::by_digest(name, Digest::new(digest)?));
        }
        // a name has no colon in it, so the first is where the tag begins
        match text.split_once(':') {
            Some((name, tag)) => {
                let name = Name::new(name)?;
                Ok(Reference::tagged(name, Tag::new(tag)?))
            }
            None => Ok(Reference::tagged(Name::new(text)?, Tag::latest())),
        }
    }

    /// The version of `name` that has the tag `tag`.
    pub fn tagged(name: Name, tag: Tag) -> Reference {
        let pointer = Pointer::Tag(tag);
        Reference { name, pointer }
    }

    /// The version of `name` whose manifest or index has the digest
    /// `digest`.
    pub fn by_digest(name: Name, digest: Digest) -> Reference {
        let pointer = Pointer::Digest(digest);
        Reference { name, pointer }
    }

    pub fn name(&self) -> &Name {
        &self.name
    }

    pub fn pointer(&self) -> &Pointer {
        &self.pointer
    }

    /// The tag, of a reference that has one.
    pub fn tag(&self) -> Option<&Tag> {
        match &self.pointer {
            Pointer::Tag(tag) => Some(tag),
            Pointer::Digest(_) => None,
        }
    }

    /// The digest, of a reference that has one.
    pub fn digest(&self) -> Option<&Digest> {
        match &self.pointer {
            Pointer::Tag(_) => None,
            Pointer::Digest(digest) => Some(digest),
        }
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pointer {
            Pointer::Tag(tag) => write!(f, "{}:{tag}", self.name),
            Pointer::Digest(digest) => write!(f, "{}@{digest}", self.name),
        }
    }
}

impl FromStr for Reference {
    type Err = Error;

    fn from_str(text: &str) -> Result<Reference> {
        Reference::new(text)
    }
}
