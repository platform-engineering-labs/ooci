//! Tar, as a layer and the archive of a layout are written, and as a layer
//! that somebody else made is read.
//!
//! What is written is one dialect, set out in `Design.md`, so that the same
//! entries are the same bytes wherever they are written. What is read is
//! whatever the tools that make layers write: ustar, pax, and GNU's long
//! names.

use crate::{Error, Result};
use std::io::{self, Read, Write};

/// The size of a block.
pub(crate) const BLOCK: usize = 512;
/// The most bytes of an extended header that are taken into memory: 1 MiB.
const EXTENDED_MAX: u64 = 1024 * 1024;
/// The largest number an 8-byte field holds: seven octal digits.
const SMALL_MAX: u64 = 0o7_777_777;
/// The largest number a 12-byte field holds: eleven octal digits.
const LARGE_MAX: u64 = 0o77_777_777_777;

/// What an entry is, as the type of its header.
pub(crate) const FILE: u8 = b'0';
pub(crate) const HARD_LINK: u8 = b'1';
pub(crate) const SYMLINK: u8 = b'2';
pub(crate) const DIRECTORY: u8 = b'5';
const PAX: u8 = b'x';
const PAX_GLOBAL: u8 = b'g';
const GNU_LONG_NAME: u8 = b'L';
const GNU_LONG_LINK: u8 = b'K';

/// What a header says of an entry.
pub(crate) struct Header<'a> {
    /// The path, with `/` at its end where it is a directory.
    pub path: &'a str,
    pub kind: u8,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// The bytes that follow the header: of a file, and of nothing else.
    pub size: u64,
    /// Whole seconds since the Unix epoch.
    pub mtime: u64,
    /// What a link is to.
    pub link: &'a str,
}

/// Whether `text` goes in a field of 100 bytes as it is: it is no longer,
/// and it is ASCII.
fn plain(text: &str) -> bool {
    text.len() <= 100 && text.is_ascii()
}

/// One record of an extended header: its own length in decimal, a space,
/// the key, `=`, the value and a newline.
fn record(key: &str, value: &str) -> String {
    let rest = format!(" {key}={value}\n");
    let mut length = rest.len() + rest.len().to_string().len();
    if length.to_string().len() > rest.len().to_string().len() {
        length += 1;
    }
    format!("{length}{rest}")
}

/// The numbers of a header.
struct Numbers {
    mode: u32,
    uid: u64,
    gid: u64,
    size: u64,
    mtime: u64,
}

/// A block of a header, with its checksum.
fn block(name: &[u8], kind: u8, numbers: &Numbers, link: &[u8]) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    let mut put = |at: usize, bytes: &[u8]| block[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &name[..name.len().min(100)]);
    put(100, format!("{:07o}", numbers.mode).as_bytes());
    put(108, format!("{:07o}", numbers.uid).as_bytes());
    put(116, format!("{:07o}", numbers.gid).as_bytes());
    put(124, format!("{:011o}", numbers.size).as_bytes());
    put(136, format!("{:011o}", numbers.mtime).as_bytes());
    put(148, b"        ");
    put(156, &[kind]);
    put(157, &link[..link.len().min(100)]);
    put(257, b"ustar\x0000");
    let sum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    block
}

/// Write the header of an entry: an extended header before it where
/// something of it does not go in its fields, and then the header itself.
pub(crate) fn header(to: &mut dyn Write, entry: &Header<'_>) -> io::Result<()> {
    // in the order of their keys
    let mut records = String::new();
    let fits = |number: u64, most: u64| if number > most { 0 } else { number };
    if u64::from(entry.gid) > SMALL_MAX {
        records.push_str(&record("gid", &entry.gid.to_string()));
    }
    if !plain(entry.link) {
        records.push_str(&record("linkpath", entry.link));
    }
    if entry.mtime > LARGE_MAX {
        records.push_str(&record("mtime", &entry.mtime.to_string()));
    }
    if !plain(entry.path) {
        records.push_str(&record("path", entry.path));
    }
    if entry.size > LARGE_MAX {
        records.push_str(&record("size", &entry.size.to_string()));
    }
    if u64::from(entry.uid) > SMALL_MAX {
        records.push_str(&record("uid", &entry.uid.to_string()));
    }
    if !records.is_empty() {
        let numbers = Numbers {
            mode: 0o644,
            uid: 0,
            gid: 0,
            size: records.len() as u64,
            mtime: 0,
        };
        to.write_all(&block(b"PaxHeader", PAX, &numbers, b""))?;
        to.write_all(records.as_bytes())?;
        pad(to, numbers.size)?;
    }
    let numbers = Numbers {
        mode: entry.mode,
        uid: fits(u64::from(entry.uid), SMALL_MAX),
        gid: fits(u64::from(entry.gid), SMALL_MAX),
        size: fits(entry.size, LARGE_MAX),
        mtime: fits(entry.mtime, LARGE_MAX),
    };
    to.write_all(&block(
        entry.path.as_bytes(),
        entry.kind,
        &numbers,
        entry.link.as_bytes(),
    ))
}

/// Write the zeros that follow `size` bytes of data, up to a whole block.
pub(crate) fn pad(to: &mut dyn Write, size: u64) -> io::Result<()> {
    let over = (size % BLOCK as u64) as usize;
    match over {
        0 => Ok(()),
        over => to.write_all(&[0u8; BLOCK][over..]),
    }
}

/// Write the end of an archive: two blocks of zeros.
pub(crate) fn end(to: &mut dyn Write) -> io::Result<()> {
    to.write_all(&[0u8; 2 * BLOCK])
}

/// An entry of an archive that is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The path as it is written, as bytes: it need not be UTF-8.
    pub path: Vec<u8>,
    pub kind: u8,
    /// The bytes of data that follow.
    pub size: u64,
    /// What a symbolic or hard link points to, as bytes.
    pub link: Vec<u8>,
}

impl Found {
    /// The path without what is written before it and after it that says
    /// nothing: `./`, `/` and a `/` at its end.
    pub(crate) fn name(&self) -> &[u8] {
        let mut name = &self.path[..];
        while let Some(rest) = name.strip_prefix(b"./").or_else(|| name.strip_prefix(b"/")) {
            name = rest;
        }
        while let Some(rest) = name.strip_suffix(b"/") {
            name = rest;
        }
        name
    }

    /// Whether it is a regular file: of the type `0`, or of the type that
    /// was written before there were types.
    pub(crate) fn is_file(&self) -> bool {
        matches!(self.kind, FILE | 0 | b'7')
    }
}

/// Reads an archive, entry by entry.
pub(crate) struct Reader<R: Read> {
    from: R,
    /// What is left of the data of the entry that was given last, with what
    /// pads it.
    left: u64,
    /// The data of that entry that has not been read.
    data: u64,
    what: String,
}

fn bad(what: &str, why: &str) -> Error {
    Error::InvalidLayer(what.to_string(), why.to_string())
}

/// The number a field holds: octal digits, or a number in base 256 where
/// its first bit is set.
fn number(what: &str, field: &[u8]) -> Result<u64> {
    if field[0] & 0x80 != 0 {
        let mut value: u64 = u64::from(field[0] & 0x7f);
        for byte in &field[1..] {
            value = value
                .checked_mul(256)
                .ok_or_else(|| bad(what, "a number is too large"))?
                + u64::from(*byte);
        }
        return Ok(value);
    }
    let text: Vec<u8> = field
        .iter()
        .copied()
        .filter(|byte| *byte != 0 && *byte != b' ')
        .collect();
    let mut value: u64 = 0;
    for digit in text {
        if !(b'0'..=b'7').contains(&digit) {
            return Err(bad(what, "a number of a header is not octal"));
        }
        value = value
            .checked_mul(8)
            .ok_or_else(|| bad(what, "a number is too large"))?
            + u64::from(digit - b'0');
    }
    Ok(value)
}

/// What is in a field before its first NUL.
fn text(field: &[u8]) -> &[u8] {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    &field[..end]
}

impl<R: Read> Reader<R> {
    /// A reader of the archive `from`, which errors name as `what`.
    pub(crate) fn new(from: R, what: impl Into<String>) -> Reader<R> {
        Reader {
            from,
            left: 0,
            data: 0,
            what: what.into(),
        }
    }

    fn fill(&mut self, block: &mut [u8]) -> Result<bool> {
        let mut at = 0;
        while at < block.len() {
            match self.from.read(&mut block[at..]) {
                Ok(0) if at == 0 => return Ok(false),
                Ok(0) => return Err(bad(&self.what, "it ends in the middle of a block")),
                Ok(read) => at += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(self.failed(error)),
            }
        }
        Ok(true)
    }

    /// What a read that failed is: what stopped it where something did, as
    /// a limit that was reached, and otherwise that it could not be read.
    fn failed(&self, error: io::Error) -> Error {
        match error.downcast::<Error>() {
            Ok(inner) => inner,
            Err(error) => Error::Io(io::Error::new(
                error.kind(),
                format!("{}: {error}", self.what),
            )),
        }
    }

    /// Pass over what is left of the entry that was given last.
    fn skip(&mut self) -> Result<()> {
        let left = self.left;
        let passed = io::copy(&mut (&mut self.from).take(left), &mut io::sink())
            .map_err(|error| self.failed(error))?;
        if passed != left {
            return Err(bad(&self.what, "it ends in the middle of an entry"));
        }
        (self.left, self.data) = (0, 0);
        Ok(())
    }

    /// The data of an extended header, which is `size` bytes.
    fn extended(&mut self, size: u64) -> Result<Vec<u8>> {
        if size > EXTENDED_MAX {
            return Err(crate::error::too_large(
                format!("an extended header of {}", self.what),
                EXTENDED_MAX,
            ));
        }
        let padded = size.div_ceil(BLOCK as u64) * BLOCK as u64;
        let mut bytes = vec![0u8; padded as usize];
        if !self.fill(&mut bytes)? && padded > 0 {
            return Err(bad(&self.what, "it ends in the middle of an entry"));
        }
        bytes.truncate(size as usize);
        Ok(bytes)
    }

    /// The next entry, or nothing at the end of the archive.
    pub(crate) fn next(&mut self) -> Result<Option<Found>> {
        self.skip()?;
        let (mut path, mut link, mut size): (Option<Vec<u8>>, Option<Vec<u8>>, Option<u64>) =
            (None, None, None);
        loop {
            let mut block = [0u8; BLOCK];
            if !self.fill(&mut block)? || block.iter().all(|byte| *byte == 0) {
                return Ok(None);
            }
            let said = number(&self.what, &block[148..156])?;
            let sum: u64 = block
                .iter()
                .enumerate()
                .map(|(at, byte)| {
                    if (148..156).contains(&at) {
                        32
                    } else {
                        u64::from(*byte)
                    }
                })
                .sum();
            if said != sum {
                return Err(bad(&self.what, "the checksum of a header is not its own"));
            }
            let kind = block[156];
            let length = number(&self.what, &block[124..136])?;
            match kind {
                PAX => {
                    let bytes = self.extended(length)?;
                    for (key, value) in records(&self.what, &bytes)? {
                        match key.as_slice() {
                            b"path" => path = Some(value),
                            b"linkpath" => link = Some(value),
                            b"size" => {
                                let digits = std::str::from_utf8(&value).ok();
                                let read = digits.and_then(|digits| digits.parse().ok());
                                size =
                                    Some(read.ok_or_else(|| {
                                        bad(&self.what, "a size is not a number")
                                    })?);
                            }
                            _ => {}
                        }
                    }
                }
                GNU_LONG_NAME => {
                    let name = self.extended(length)?;
                    path = Some(text(&name).to_vec());
                }
                GNU_LONG_LINK => {
                    let target = self.extended(length)?;
                    link = Some(text(&target).to_vec());
                }
                PAX_GLOBAL => {
                    self.extended(length)?;
                }
                _ => {
                    let path = path.unwrap_or_else(|| {
                        let (name, prefix) = (text(&block[0..100]), text(&block[345..500]));
                        let ustar = &block[257..262] == b"ustar" && block[262] == 0;
                        match ustar && !prefix.is_empty() {
                            true => [prefix, b"/", name].concat(),
                            false => name.to_vec(),
                        }
                    });
                    let link = link.unwrap_or_else(|| text(&block[157..257]).to_vec());
                    // a link, a device and a directory have no data after
                    // their headers, whatever their headers say
                    let found = Found {
                        path,
                        kind,
                        size: 0,
                        link,
                    };
                    let size = match (b'1'..=b'6').contains(&kind) {
                        true => 0,
                        false => size.unwrap_or(length),
                    };
                    self.data = size;
                    self.left = size
                        .checked_next_multiple_of(BLOCK as u64)
                        .ok_or_else(|| bad(&self.what, "a size is too large"))?;
                    return Ok(Some(Found { size, ..found }));
                }
            }
        }
    }

    /// Write the data of the entry that was given last to `to`.
    pub(crate) fn data(&mut self, to: &mut dyn Write) -> Result<()> {
        let data = self.data;
        let copied =
            io::copy(&mut (&mut self.from).take(data), to).map_err(|error| self.failed(error))?;
        if copied != data {
            return Err(bad(&self.what, "it ends in the middle of an entry"));
        }
        self.left -= data;
        self.data = 0;
        Ok(())
    }

    /// Read what is after the end of the archive, to the end of what it is
    /// read from: so that all of it has passed whatever counts it.
    pub(crate) fn drain(&mut self) -> Result<()> {
        io::copy(&mut self.from, &mut io::sink()).map_err(|error| self.failed(error))?;
        Ok(())
    }
}

/// The records of an extended header.
fn records(what: &str, mut bytes: &[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let invalid = || bad(what, "an extended header is not written as one is");
    let mut found = Vec::new();
    while !bytes.is_empty() {
        let space = bytes
            .iter()
            .position(|byte| *byte == b' ')
            .ok_or_else(invalid)?;
        let length: usize = std::str::from_utf8(&bytes[..space])
            .ok()
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(invalid)?;
        if length <= space + 1 || length > bytes.len() || bytes[length - 1] != b'\n' {
            return Err(invalid());
        }
        let record = &bytes[space + 1..length - 1];
        let equals = record
            .iter()
            .position(|byte| *byte == b'=')
            .ok_or_else(invalid)?;
        found.push((record[..equals].to_vec(), record[equals + 1..].to_vec()));
        bytes = &bytes[length..];
    }
    Ok(found)
}
