//! Owners that are names: which number a user or a group of an image is.
//!
//! A layer has numbers and no names. A name is a number only inside an
//! image, where the image's own `/etc/passwd` and `/etc/group` say which.

use crate::{Digest, Error, Layout, Result};
use std::collections::BTreeMap;

/// The most bytes of `/etc/passwd` or `/etc/group` that are read out of an
/// image: 4 MiB.
pub const OWNERS_FILE_MAX: u64 = 4 * 1024 * 1024;

/// The users and the groups of an image, by name.
///
/// `root` is 0, whatever the image says and whether it says anything. Any
/// other name is the number the image's `/etc/passwd` or `/etc/group` gives
/// it. Where the image has no such file, or the name is not in it, there is
/// no number for the name, and an image that needs one is not built.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owners {
    users: Option<BTreeMap<String, u32>>,
    groups: Option<BTreeMap<String, u32>>,
}

/// The names of `file` and the number each has, which is the field `at` of
/// its line. `invalid` makes the error for a line that is not one.
fn names(file: &[u8], at: usize, invalid: fn(String) -> Error) -> Result<BTreeMap<String, u32>> {
    let text = std::str::from_utf8(file).map_err(|_| invalid("it is not UTF-8".to_string()))?;
    let mut found = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        // a line of nothing, a comment, and what names another source of
        // users are no user
        if line.is_empty() || line.starts_with(['#', '+', '-']) {
            continue;
        }
        let bad = |why: &str| invalid(format!("line {}: {why}", number + 1));
        let fields: Vec<&str> = line.split(':').collect();
        let name = fields[0];
        if name.is_empty() {
            return Err(bad("it has no name"));
        }
        let id = fields.get(at).ok_or_else(|| bad("it has too few fields"))?;
        let id: u32 = id.parse().map_err(|_| bad("its id is not a number"))?;
        // the first line of a name is the one that is looked up
        found.entry(name.to_string()).or_insert(id);
    }
    Ok(found)
}

impl Owners {
    /// The users that the bytes of an image's `/etc/passwd` say there are,
    /// and the groups that the bytes of its `/etc/group` say, where the
    /// image has each.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidPasswd`] and [`Error::InvalidGroup`] for a file with
    /// a line that has no name, fewer than three fields, or an id that is
    /// not a number.
    pub fn new(passwd: Option<&[u8]>, group: Option<&[u8]>) -> Result<Owners> {
        Ok(Owners {
            users: passwd
                .map(|file| names(file, 2, Error::InvalidPasswd))
                .transpose()?,
            groups: group
                .map(|file| names(file, 2, Error::InvalidGroup))
                .transpose()?,
        })
    }

    /// The users and the groups of the image whose manifest is `manifest`
    /// in `layout`: what its layers have at `etc/passwd` and `etc/group`.
    ///
    /// # Errors
    ///
    /// What [`Layout::read_file`] and [`Owners::new`] give.
    pub fn of_image(layout: &Layout, manifest: &Digest) -> Result<Owners> {
        let passwd = layout.read_file(manifest, "etc/passwd", OWNERS_FILE_MAX)?;
        let group = layout.read_file(manifest, "etc/group", OWNERS_FILE_MAX)?;
        Owners::new(passwd.as_deref(), group.as_deref())
    }

    /// The number of the user `name`.
    ///
    /// # Errors
    ///
    /// [`Error::NoPasswd`] where the image has no `/etc/passwd`, and
    /// [`Error::UnknownUser`] where the name is not in it.
    pub fn uid(&self, name: &str) -> Result<u32> {
        if name == "root" {
            return Ok(0);
        }
        let users = self
            .users
            .as_ref()
            .ok_or_else(|| Error::NoPasswd(name.to_string()))?;
        let unknown = || Error::UnknownUser(name.to_string());
        users.get(name).copied().ok_or_else(unknown)
    }

    /// The number of the group `name`.
    ///
    /// # Errors
    ///
    /// [`Error::NoGroup`] where the image has no `/etc/group`, and
    /// [`Error::UnknownGroup`] where the name is not in it.
    pub fn gid(&self, name: &str) -> Result<u32> {
        if name == "root" {
            return Ok(0);
        }
        let groups = self
            .groups
            .as_ref()
            .ok_or_else(|| Error::NoGroup(name.to_string()))?;
        let unknown = || Error::UnknownGroup(name.to_string());
        groups.get(name).copied().ok_or_else(unknown)
    }
}
