//! A layer made from entries, a file read out of an image's layers, and
//! owners that are names.

mod common;

use common::empty;
use ooci::{
    Compression, Descriptor, Digest, Entry, LAYER_GZIP_MEDIA_TYPE, LAYER_MEDIA_TYPE,
    LAYER_ZSTD_MEDIA_TYPE, Layer, LayerOptions, Layout, Owners, Paths, media_type, write_layer,
};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};

/// What is in a layer, to make its entries from more than once.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Thing {
    Dir(&'static str, u32),
    File(&'static str, u32, Vec<u8>),
    Link(&'static str, &'static str),
    Hard(&'static str, &'static str),
}

fn entry(thing: &Thing) -> Entry<'_> {
    match thing {
        Thing::Dir(path, mode) => Entry::directory(*path, *mode),
        Thing::File(path, mode, bytes) => Entry::file(*path, *mode, bytes.len() as u64, &bytes[..]),
        Thing::Link(path, target) => Entry::symlink(*path, *target),
        Thing::Hard(path, target) => Entry::hard_link(*path, *target),
    }
}

fn tar_of(entries: Vec<Entry<'_>>, mtime: u64) -> ooci::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    write_layer(entries, mtime, &mut bytes)?;
    Ok(bytes)
}

fn code(entries: Vec<Entry<'_>>) -> &'static str {
    match tar_of(entries, 0) {
        Ok(_) => "ok",
        Err(error) => error.code(),
    }
}

const LONG: &str = "opt/a-directory-with-a-name-that-is-long/and-another-that-is-long-as-well/and-a-third/a-file-whose-path-is-over-a-hundred-bytes";

fn very_long() -> &'static str {
    let part = "a-part-of-thirty-two-bytes-in-it";
    let path = format!("deep/{}/file", [part; 9].join("/"));
    assert!(path.len() > 255);
    Box::leak(path.into_boxed_str())
}

/// A layer with one of everything in it.
fn things() -> Vec<Thing> {
    vec![
        Thing::File("usr/bin/app", 0o755, b"#!/bin/sh\necho app\n".to_vec()),
        Thing::Dir("usr", 0o755),
        Thing::Dir("var/empty", 0o700),
        Thing::File("etc/empty", 0o644, Vec::new()),
        Thing::File("usr/bin/su", 0o4755, vec![7; 1000]),
        Thing::Dir("tmp", 0o1777),
        Thing::Link("usr/bin/sh", "app"),
        Thing::Link("etc/dangling", "/nowhere/../at all"),
        Thing::Hard("usr/bin/app2", "usr/bin/app"),
        Thing::File("caf\u{e9}/\u{65e5}\u{672c}.txt", 0o600, "not ASCII".into()),
        Thing::File(LONG, 0o644, vec![1; 513]),
        Thing::File(very_long(), 0o644, vec![2; 512]),
        Thing::File("a-b", 0o644, b"sorts between a and a/b".to_vec()),
        Thing::File("a/b", 0o644, b"x".to_vec()),
    ]
}

#[test]
fn the_same_entries_are_the_same_bytes_in_whatever_order() {
    let things = things();
    let forward = tar_of(things.iter().map(entry).collect(), 0).unwrap();
    let backward = tar_of(things.iter().rev().map(entry).collect(), 0).unwrap();
    assert_eq!(forward, backward);
    let mut rotated: Vec<&Thing> = things.iter().collect();
    rotated.rotate_left(5);
    assert_eq!(
        tar_of(rotated.into_iter().map(entry).collect(), 0).unwrap(),
        forward
    );
    // whole blocks, and two of zeros at its end
    assert_eq!(forward.len() % 512, 0);
    assert!(
        forward[forward.len() - 1024..]
            .iter()
            .all(|byte| *byte == 0)
    );
    // nothing of the day: another time for the layer is other bytes, and
    // the same time is the same
    assert_ne!(
        tar_of(things.iter().map(entry).collect(), 1).unwrap(),
        forward
    );
    // and no name of a user or a group, nor of this machine
    for name in ["root", "wheel", "staff"] {
        assert!(
            !forward
                .windows(name.len())
                .any(|part| part == name.as_bytes()),
            "{name}"
        );
    }
}

/// What the `tar` crate, which is another reader than the one here, finds
/// in a layer: for each entry its path, its type, its mode, its owner, its
/// time, what it links to and its contents.
type Read6 = (String, char, u32, (u64, u64), u64, String, Vec<u8>);

fn read_back(bytes: &[u8]) -> Vec<Read6> {
    let mut archive = tar::Archive::new(bytes);
    let mut found = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let header = entry.header().clone();
        let kind = match header.entry_type() {
            tar::EntryType::Regular => 'f',
            tar::EntryType::Directory => 'd',
            tar::EntryType::Symlink => 'l',
            tar::EntryType::Link => 'h',
            other => panic!("{other:?}"),
        };
        let path = entry.path().unwrap().to_str().unwrap().to_string();
        let link = entry.link_name().unwrap();
        let link = link
            .map(|link| link.to_str().unwrap().to_string())
            .unwrap_or_default();
        // no name of a user or a group is written
        assert_eq!(header.username().unwrap(), Some(""));
        assert_eq!(header.groupname().unwrap(), Some(""));
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).unwrap();
        assert_eq!(contents.len() as u64, entry.size());
        let owner = (entry.header().uid().unwrap(), entry.header().gid().unwrap());
        let mtime = entry.header().mtime().unwrap();
        found.push((
            path,
            kind,
            header.mode().unwrap(),
            owner,
            mtime,
            link,
            contents,
        ));
    }
    found
}

#[test]
fn a_layer_is_read_back_as_the_entries_it_was_made_of() {
    let things = things();
    let entries: Vec<Entry<'_>> = things
        .iter()
        .map(|thing| match thing {
            // one with an owner and a time of its own, and one whose owner
            // is a number that no field of a header holds
            Thing::File("usr/bin/su", ..) => entry(thing).owner(0, 4).mtime(1_700_000_000),
            Thing::File("a/b", ..) => entry(thing).owner(3_000_000, 4_000_000_000),
            Thing::Dir("var/empty", _) => entry(thing).owner(65534, 65534),
            _ => entry(thing),
        })
        .collect();
    let bytes = tar_of(entries, 86400).unwrap();
    let found = read_back(&bytes);

    let root = (0, 0);
    let f = |path: &str, mode: u32, contents: &[u8]| {
        (
            path.to_string(),
            'f',
            mode,
            root,
            86400,
            String::new(),
            contents.to_vec(),
        )
    };
    let d = |path: &str, mode: u32| {
        (
            format!("{path}/"),
            'd',
            mode,
            root,
            86400,
            String::new(),
            Vec::new(),
        )
    };
    let l = |path: &str, target: &str| {
        (
            path.to_string(),
            'l',
            0o777,
            root,
            86400,
            target.to_string(),
            Vec::new(),
        )
    };
    let part = "a-part-of-thirty-two-bytes-in-it";
    let mut deep: Vec<Read6> = (1..=9)
        .map(|count| d(&format!("deep/{}", [part; 9][..count].join("/")), 0o755))
        .collect();
    // in the order of their paths as bytes: a directory before what is in
    // it, and a directory that no entry names where it would be
    let mut expected = vec![
        d("a", 0o755),
        f("a-b", 0o644, b"sorts between a and a/b"),
        (
            "a/b".to_string(),
            'f',
            0o644,
            (3_000_000, 4_000_000_000),
            86400,
            String::new(),
            b"x".to_vec(),
        ),
        d("caf\u{e9}", 0o755),
        f("caf\u{e9}/\u{65e5}\u{672c}.txt", 0o600, b"not ASCII"),
        d("deep", 0o755),
    ];
    expected.append(&mut deep);
    expected.extend([
        f(very_long(), 0o644, &[2; 512]),
        d("etc", 0o755),
        l("etc/dangling", "/nowhere/../at all"),
        f("etc/empty", 0o644, b""),
        d("opt", 0o755),
        d("opt/a-directory-with-a-name-that-is-long", 0o755),
        d(
            "opt/a-directory-with-a-name-that-is-long/and-another-that-is-long-as-well",
            0o755,
        ),
        d(
            "opt/a-directory-with-a-name-that-is-long/and-another-that-is-long-as-well/and-a-third",
            0o755,
        ),
        f(LONG, 0o644, &[1; 513]),
        d("tmp", 0o1777),
        d("usr", 0o755),
        d("usr/bin", 0o755),
        f("usr/bin/app", 0o755, b"#!/bin/sh\necho app\n"),
        // a hard link has what the file it is has
        (
            "usr/bin/app2".to_string(),
            'h',
            0o755,
            root,
            86400,
            "usr/bin/app".to_string(),
            Vec::new(),
        ),
        l("usr/bin/sh", "app"),
        (
            "usr/bin/su".to_string(),
            'f',
            0o4755,
            (0, 4),
            1_700_000_000,
            String::new(),
            vec![7; 1000],
        ),
        d("var", 0o755),
        (
            "var/empty/".to_string(),
            'd',
            0o700,
            (65534, 65534),
            86400,
            String::new(),
            Vec::new(),
        ),
    ]);
    assert_eq!(found.len(), expected.len());
    for (found, expected) in found.iter().zip(&expected) {
        assert_eq!(found, expected);
    }
}

#[test]
fn a_file_of_more_than_eight_gibibytes_has_its_size_in_an_extended_header() {
    /// Keeps the first bytes of what is written to it, and counts the rest.
    struct Head(Vec<u8>, u64);
    impl Write for Head {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.len() < 4096 {
                self.0.extend_from_slice(bytes);
            }
            self.1 += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // one byte more than eleven octal digits hold, read from nowhere and
    // written to nowhere
    let size: u64 = 8 * 1024 * 1024 * 1024;
    let zeros = std::io::repeat(0).take(size);
    let mut head = Head(Vec::new(), 0);
    write_layer(vec![Entry::file("big", 0o644, size, zeros)], 0, &mut head).unwrap();
    // an extended header and its record, the header, the data, and the end
    assert_eq!(head.1, 512 + 512 + 512 + size + 1024);
    let record = b"19 size=8589934592\n";
    assert_eq!(&head.0[512..512 + record.len()], record);
    let mut archive = tar::Archive::new(&head.0[..]);
    let entry = archive.entries().unwrap().next().unwrap().unwrap();
    assert_eq!(entry.size(), size);
    assert_eq!(entry.path().unwrap().to_str(), Some("big"));

    // one byte fewer goes in the header itself
    let mut head = Head(Vec::new(), 0);
    let zeros = std::io::repeat(0).take(size - 1);
    write_layer(
        vec![Entry::file("big", 0o644, size - 1, zeros)],
        0,
        &mut head,
    )
    .unwrap();
    assert_eq!(head.1, 512 + size - 1 + 1 + 1024);
    assert_eq!(&head.0[124..136], b"77777777777\0");
}

#[test]
fn what_is_not_an_entry_of_a_layer_is_refused() {
    let file = |path: &'static str| Entry::file(path, 0o644, 1, &b"x"[..]);
    let bad = "invalid-entry";
    for path in [
        "",
        "/etc/passwd",
        "etc/",
        "etc//passwd",
        ".",
        "..",
        "./etc",
        "etc/./passwd",
        "etc/../passwd",
        "etc/..",
        "etc/passwd\0",
        "/",
    ] {
        assert_eq!(code(vec![file(path)]), bad, "{path:?}");
        assert_eq!(code(vec![Entry::directory(path, 0o755)]), bad, "{path:?}");
    }
    assert_eq!(code(vec![file("etc/...")]), "ok");
    assert_eq!(code(vec![file(".hidden")]), "ok");
    // a whiteout is not made here
    assert_eq!(code(vec![file("etc/.wh.passwd")]), bad);
    assert_eq!(code(vec![file(".wh..wh..opq")]), bad);
    // a mode is twelve bits
    assert_eq!(code(vec![Entry::directory("a", 0o10000)]), bad);
    assert_eq!(code(vec![Entry::file("a", 0o100644, 0, &b""[..])]), bad);
    assert_eq!(code(vec![Entry::directory("a", 0o7777)]), "ok");
    assert_eq!(code(vec![Entry::symlink("a", "")]), bad);

    // a path that is given twice, as whatever
    assert_eq!(code(vec![file("a"), file("a")]), "duplicate-entry");
    assert_eq!(
        code(vec![file("a"), Entry::directory("a", 0o755)]),
        "duplicate-entry"
    );
    assert_eq!(
        code(vec![file("a/b"), Entry::symlink("a/b", "c")]),
        "duplicate-entry"
    );

    // what is in something that is not a directory
    assert_eq!(code(vec![file("a"), file("a/b")]), "not-a-directory");
    assert_eq!(
        code(vec![Entry::symlink("a", "b"), file("a/b/c")]),
        "not-a-directory"
    );
    assert_eq!(
        code(vec![file("a"), Entry::hard_link("b", "a"), file("b/c")]),
        "not-a-directory"
    );
    assert_eq!(code(vec![Entry::directory("a", 0o755), file("a/b")]), "ok");

    // a hard link is to a regular file of the layer that is before it
    let link = "invalid-hard-link";
    assert_eq!(code(vec![file("a"), Entry::hard_link("b", "a")]), "ok");
    assert_eq!(code(vec![Entry::hard_link("b", "a")]), link);
    assert_eq!(code(vec![file("b"), Entry::hard_link("a", "b")]), link);
    assert_eq!(
        code(vec![file("a"), Entry::hard_link("a", "a")]),
        "duplicate-entry"
    );
    assert_eq!(
        code(vec![
            Entry::directory("a", 0o755),
            Entry::hard_link("b", "a")
        ]),
        link
    );
    assert_eq!(
        code(vec![Entry::symlink("a", "x"), Entry::hard_link("b", "a")]),
        link
    );
    assert_eq!(
        code(vec![
            file("a"),
            Entry::hard_link("b", "a"),
            Entry::hard_link("c", "b")
        ]),
        link
    );
    assert_eq!(code(vec![file("a"), Entry::hard_link("b", "/a")]), link);
    assert_eq!(code(vec![file("a"), Entry::hard_link("b", "./a")]), link);

    // a file whose contents are not as many bytes as it was said to be
    let said = |size: u64| vec![Entry::file("a", 0o644, size, &b"four"[..])];
    assert_eq!(code(said(4)), "ok");
    assert_eq!(code(said(3)), "size-mismatch");
    assert_eq!(code(said(5)), "size-mismatch");
    assert_eq!(code(said(0)), "size-mismatch");
    // and one that cannot be read
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the disk is gone"))
        }
    }
    let error = tar_of(vec![Entry::file("a/b", 0o644, 1, Broken)], 0).unwrap_err();
    assert_eq!(error.code(), "io");
    assert!(error.to_string().contains("a/b"), "{error}");
}

#[test]
fn the_tar_commands_of_this_machine_list_a_layer_without_a_word() {
    let things = things();
    let bytes = tar_of(things.iter().map(entry).collect(), 0).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("layer.tar");
    std::fs::write(&file, &bytes).unwrap();
    let mut ran = 0;
    for command in ["tar", "bsdtar"] {
        // where the command is not on this machine, there is nothing to ask
        let Ok(output) = std::process::Command::new(command)
            .arg("-tvf")
            .arg(&file)
            .output()
        else {
            continue;
        };
        ran += 1;
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && said.is_empty(),
            "{command}: {said}"
        );
        let listed = String::from_utf8_lossy(&output.stdout);
        assert_eq!(listed.lines().count(), read_back(&bytes).len(), "{command}");
        assert!(listed.contains(very_long()), "{command}: {listed}");
        assert!(
            listed.contains("usr/bin/app2 link to usr/bin/app"),
            "{command}: {listed}"
        );
        // and it is unpacked as what it is
        let into = dir.path().join(command);
        std::fs::create_dir(&into).unwrap();
        let output = std::process::Command::new(command)
            .arg("-xf")
            .arg(&file)
            .arg("-C")
            .arg(&into)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && said.is_empty(),
            "{command}: {said}"
        );
        assert_eq!(std::fs::read(into.join(LONG)).unwrap(), vec![1; 513]);
        assert_eq!(std::fs::read(into.join(very_long())).unwrap(), vec![2; 512]);
        assert_eq!(
            std::fs::read(into.join("usr/bin/app2")).unwrap(),
            b"#!/bin/sh\necho app\n"
        );
    }
    eprintln!("{ran} tar commands listed the layer");
}

#[test]
fn a_layer_is_added_to_a_layout_with_its_digest_and_its_diff_id() {
    let made = empty();
    let things = things();
    let tar = tar_of(things.iter().map(entry).collect(), 0).unwrap();

    let mut plain = LayerOptions::default();
    plain.compression = Compression::None;
    let layer = made
        .layout
        .add_layer(things.iter().map(entry).collect(), &plain)
        .unwrap();
    assert_eq!(layer.diff_id, Digest::of(&tar));
    assert_eq!(
        layer.descriptor,
        Descriptor::new(LAYER_MEDIA_TYPE, Digest::of(&tar), tar.len() as u64)
    );
    assert_eq!(
        std::fs::read(made.layout.blob_path(&layer.descriptor.digest)).unwrap(),
        tar
    );

    // with gzip, which is what is made where nothing is said, the diff_id
    // is the same and the blob is the tar once it is not compressed
    let gzip = LayerOptions::default();
    assert_eq!(gzip.compression, Compression::Gzip);
    let zipped = made
        .layout
        .add_layer(things.iter().map(entry).collect(), &gzip)
        .unwrap();
    assert_eq!(zipped.diff_id, layer.diff_id);
    assert_eq!(zipped.descriptor.media_type, LAYER_GZIP_MEDIA_TYPE);
    let blob = std::fs::read(made.layout.blob_path(&zipped.descriptor.digest)).unwrap();
    assert_eq!(zipped.descriptor.digest, Digest::of(&blob));
    assert_eq!(zipped.descriptor.size, blob.len() as u64);
    assert!(blob.len() < tar.len());
    let mut unzipped = Vec::new();
    flate2::read::GzDecoder::new(&blob[..])
        .read_to_end(&mut unzipped)
        .unwrap();
    assert_eq!(unzipped, tar);
    // nothing of the day or of the machine in its header: no time, no
    // name, and no operating system
    assert_eq!(&blob[..4], [0x1f, 0x8b, 8, 0]);
    assert_eq!(&blob[4..8], [0, 0, 0, 0]);
    assert_eq!(blob[9], 255);
    // made again, from the entries in another order, it is the same blob
    let again = made
        .layout
        .add_layer(things.iter().rev().map(entry).collect(), &gzip)
        .unwrap();
    assert_eq!(again, zipped);

    // with zstd, the diff_id is the same, the blob is a zstd frame of the
    // tar, and the same entries in another order are the same blob
    let mut zstd_options = LayerOptions::default();
    zstd_options.compression = Compression::Zstd;
    let zstd_layer = made
        .layout
        .add_layer(things.iter().map(entry).collect(), &zstd_options)
        .unwrap();
    assert_eq!(zstd_layer.diff_id, layer.diff_id);
    assert_eq!(zstd_layer.descriptor.media_type, LAYER_ZSTD_MEDIA_TYPE);
    let zstd_blob = std::fs::read(made.layout.blob_path(&zstd_layer.descriptor.digest)).unwrap();
    assert_eq!(zstd_layer.descriptor.digest, Digest::of(&zstd_blob));
    assert_eq!(zstd_layer.descriptor.size, zstd_blob.len() as u64);
    assert!(zstd_blob.len() < tar.len());
    // zstd frame magic number
    assert_eq!(&zstd_blob[..4], [0x28, 0xb5, 0x2f, 0xfd]);
    let mut unzstd = Vec::new();
    zstd::stream::read::Decoder::new(&zstd_blob[..])
        .unwrap()
        .read_to_end(&mut unzstd)
        .unwrap();
    assert_eq!(unzstd, tar);
    let again_zstd = made
        .layout
        .add_layer(things.iter().rev().map(entry).collect(), &zstd_options)
        .unwrap();
    assert_eq!(again_zstd, zstd_layer);

    // a layer the layout has is one whose diff_id is worked out by reading
    for has in [&layer, &zipped, &zstd_layer] {
        assert_eq!(made.layout.layer(&has.descriptor).unwrap(), *has);
    }
    let nondist_zstd = Descriptor::new(
        "application/vnd.oci.image.layer.nondistributable.v1.tar+zstd",
        zstd_layer.descriptor.digest.clone(),
        zstd_layer.descriptor.size,
    );
    assert_eq!(
        made.layout.layer(&nondist_zstd).unwrap().diff_id,
        layer.diff_id
    );
    let other = Descriptor::new(
        "application/vnd.oci.image.layer.v1.tar+lz4",
        zipped.descriptor.digest.clone(),
        1,
    );
    assert_eq!(
        made.layout.layer(&other).unwrap_err().code(),
        "unsupported-layer"
    );
    let absent = Descriptor::new(LAYER_MEDIA_TYPE, Digest::of(b"absent"), 6);
    assert_eq!(made.layout.layer(&absent).unwrap_err().code(), "not-found");

    // entries that are refused leave nothing
    let before = common::blobs(&made.layout);
    let twice = vec![Entry::directory("a", 0o755), Entry::directory("a", 0o755)];
    assert_eq!(
        made.layout.add_layer(twice, &gzip).unwrap_err().code(),
        "duplicate-entry"
    );
    let short = vec![Entry::file("a", 0o644, 9, &b"four"[..])];
    assert_eq!(
        made.layout.add_layer(short, &gzip).unwrap_err().code(),
        "size-mismatch"
    );
    assert_eq!(common::blobs(&made.layout), before);
    // and a layer of nothing is a layer
    let nothing = made.layout.add_layer(Vec::new(), &plain).unwrap();
    assert_eq!(nothing.descriptor.size, 1024);
}

#[cfg(unix)]
#[test]
fn entries_are_made_from_a_directory_with_owners_that_are_said() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::create_dir_all(root.join("var/empty")).unwrap();
    std::fs::write(root.join("usr/bin/app"), b"run me").unwrap();
    std::fs::write(root.join("readme"), b"read me").unwrap();
    std::os::unix::fs::symlink("app", root.join("usr/bin/sh")).unwrap();
    let mode = |path: &str, mode: u32| {
        std::fs::set_permissions(root.join(path), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode("usr/bin/app", 0o750);
    mode("readme", 0o604);
    mode("var/empty", 0o700);
    mode("usr", 0o755);
    mode("usr/bin", 0o755);
    mode("var", 0o755);

    let entries = Entry::from_directory(&root, 1000, 100).unwrap();
    let mut paths: Vec<&str> = entries.iter().map(Entry::path).collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "readme",
            "usr",
            "usr/bin",
            "usr/bin/app",
            "usr/bin/sh",
            "var",
            "var/empty"
        ]
    );
    let found = read_back(&tar_of(entries, 5).unwrap());
    // what the disk says of who owns a file and when it was changed is not
    // in the layer: the owner is the one that was said, and the time the
    // layer's
    let owner = (1000, 100);
    let expected: Vec<Read6> = vec![
        (
            "readme".into(),
            'f',
            0o604,
            owner,
            5,
            String::new(),
            b"read me".to_vec(),
        ),
        (
            "usr/".into(),
            'd',
            0o755,
            owner,
            5,
            String::new(),
            Vec::new(),
        ),
        (
            "usr/bin/".into(),
            'd',
            0o755,
            owner,
            5,
            String::new(),
            Vec::new(),
        ),
        (
            "usr/bin/app".into(),
            'f',
            0o750,
            owner,
            5,
            String::new(),
            b"run me".to_vec(),
        ),
        (
            "usr/bin/sh".into(),
            'l',
            0o777,
            owner,
            5,
            "app".into(),
            Vec::new(),
        ),
        (
            "var/".into(),
            'd',
            0o755,
            owner,
            5,
            String::new(),
            Vec::new(),
        ),
        (
            "var/empty/".into(),
            'd',
            0o700,
            owner,
            5,
            String::new(),
            Vec::new(),
        ),
    ];
    assert_eq!(found, expected);
    // the same directory is the same layer, whenever it is read
    let again = tar_of(Entry::from_directory(&root, 1000, 100).unwrap(), 5).unwrap();
    assert_eq!(read_back(&again), expected);
}

/// A layer that another tool made: with `tar`'s own writer, in the GNU
/// dialect where `gnu` is set and otherwise in ustar, and compressed.
fn foreign(layout: &Layout, files: &[(&str, Option<&[u8]>)], gnu: bool) -> Descriptor {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, contents) in files {
        let mut header = if gnu {
            tar::Header::new_gnu()
        } else {
            tar::Header::new_ustar()
        };
        match contents {
            Some(bytes) => {
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, path, *bytes).unwrap();
            }
            None => {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(0o755);
                header.set_cksum();
                builder.append_data(&mut header, path, &b""[..]).unwrap();
            }
        }
    }
    let tar = builder.into_inner().unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&tar).unwrap();
    let blob = gzip.finish().unwrap();
    let digest = Digest::of(&blob);
    layout.add_blob(&digest, &mut &blob[..]).unwrap();
    Descriptor::new(
        "application/vnd.docker.image.rootfs.diff.tar.gzip",
        digest,
        blob.len() as u64,
    )
}

/// An image in `layout` whose layers are `layers`, the lowest first.
fn image_of(layout: &Layout, layers: &[Descriptor]) -> Digest {
    let config = common::blob(layout, "application/vnd.oci.image.config.v1+json", b"{}");
    let manifest = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": media_type::OCI_MANIFEST,
        "config": config,
        "layers": layers,
    });
    layout
        .add_manifest(manifest.to_string().as_bytes())
        .unwrap()
        .digest
}

#[test]
fn a_file_is_read_out_of_the_layers_of_an_image() {
    let made = empty();
    let layout = &made.layout;
    let long = format!("{}/passwd", ["a-directory-with-a-long-name"; 5].join("/"));
    let bottom = foreign(
        layout,
        &[
            ("etc/", None),
            ("etc/passwd", Some(b"bottom")),
            ("etc/group", Some(b"bottom group")),
            ("./etc/hosts", Some(b"hosts")),
            ("srv/data/file", Some(b"data")),
            ("opt/tool/file", Some(b"tool")),
            ("usr/share/doc", Some(b"doc")),
            (&long, Some(b"a long name")),
        ],
        true,
    );
    let middle = foreign(
        layout,
        &[
            ("etc/passwd", Some(b"middle")),
            // the same path twice in a layer: the last is the one it has
            ("etc/twice", Some(b"first")),
            ("etc/twice", Some(b"second")),
            // taken away: one file, a directory, and everything in one
            ("etc/.wh.group", Some(b"")),
            (".wh.srv", Some(b"")),
            ("opt/tool/.wh..wh..opq", Some(b"")),
            ("opt/tool/new", Some(b"new")),
            // a file where a directory was
            ("usr/share", Some(b"a file now")),
        ],
        false,
    );
    let top = foreign(
        layout,
        &[
            ("etc/motd", Some(b"top")),
            ("etc/group", Some(b"top group")),
        ],
        false,
    );
    let read =
        |layers: &[Descriptor], path: &str| layout.read_file(&image_of(layout, layers), path, 1024);
    let all = [bottom.clone(), middle.clone(), top.clone()];
    let text = |found: ooci::Result<Option<Vec<u8>>>| {
        found
            .unwrap()
            .map(|bytes| String::from_utf8(bytes).unwrap())
    };

    // the top layer that has a path is the one that is believed
    assert_eq!(text(read(&all, "etc/passwd")).as_deref(), Some("middle"));
    assert_eq!(text(read(&all, "/etc/passwd")).as_deref(), Some("middle"));
    assert_eq!(
        text(read(std::slice::from_ref(&bottom), "etc/passwd")).as_deref(),
        Some("bottom")
    );
    assert_eq!(text(read(&all, "etc/motd")).as_deref(), Some("top"));
    assert_eq!(text(read(&all, "etc/hosts")).as_deref(), Some("hosts"));
    assert_eq!(text(read(&all, "etc/twice")).as_deref(), Some("second"));
    assert_eq!(text(read(&all, &long)).as_deref(), Some("a long name"));
    assert_eq!(text(read(&all, "etc/absent")), None);
    // what a layer took away is not there, unless a layer above put it back
    let lower = [bottom.clone(), middle.clone()];
    assert_eq!(text(read(&lower, "etc/group")), None);
    assert_eq!(text(read(&all, "etc/group")).as_deref(), Some("top group"));
    assert_eq!(text(read(&all, "srv/data/file")), None);
    assert_eq!(text(read(&all, "opt/tool/file")), None);
    assert_eq!(text(read(&all, "opt/tool/new")).as_deref(), Some("new"));
    assert_eq!(text(read(&all, "usr/share/doc")), None);
    assert_eq!(text(read(&all, "usr/share")).as_deref(), Some("a file now"));

    // what is there and is not a file
    assert_eq!(read(&all, "etc").unwrap_err().code(), "not-a-file");
    // more than was asked for at most
    let error = layout
        .read_file(&image_of(layout, &all), "etc/passwd", 5)
        .unwrap_err();
    assert_eq!(error.code(), "too-large");
    assert_eq!(
        read(&all, "etc/../etc/passwd").unwrap_err().code(),
        "invalid-entry"
    );

    // a layer that was changed where it lies is not read
    let path = layout.blob_path(&top.digest);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[20] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(
        read(&all, "etc/passwd").unwrap_err().code(),
        "digest-mismatch"
    );
    // nor one that is no tar, or of a kind that is not read
    let junk = vec![b'x'; 2048];
    let digest = Digest::of(&junk);
    layout.add_blob(&digest, &mut &junk[..]).unwrap();
    let not_tar = Descriptor::new(LAYER_MEDIA_TYPE, digest.clone(), 2048);
    assert_eq!(
        read(&[not_tar], "etc/passwd").unwrap_err().code(),
        "invalid-layer"
    );
    let other = Descriptor::new("application/vnd.oci.image.layer.v1.tar+lz4", digest, 2048);
    assert_eq!(
        read(&[other], "etc/passwd").unwrap_err().code(),
        "unsupported-layer"
    );
    // and of an index no file is read
    let index = layout.add_index(&[]).unwrap();
    assert_eq!(
        layout
            .read_file(&index.digest, "etc/passwd", 9)
            .unwrap_err()
            .code(),
        "invalid-manifest"
    );

    // a layer that was made here is read as any other, with gzip or zstd
    let entries = vec![Entry::file("etc/passwd", 0o644, 4, &b"ours"[..])];
    let Layer { descriptor, .. } = layout.add_layer(entries, &LayerOptions::default()).unwrap();
    assert_eq!(
        text(read(&[bottom.clone(), descriptor], "etc/passwd")).as_deref(),
        Some("ours")
    );

    let mut zstd_options = LayerOptions::default();
    zstd_options.compression = Compression::Zstd;
    let zstd_entries = vec![Entry::file("etc/passwd", 0o644, 8, &b"zstdours"[..])];
    let Layer {
        descriptor: zstd_layer,
        ..
    } = layout.add_layer(zstd_entries, &zstd_options).unwrap();
    assert_eq!(
        text(read(&[bottom.clone(), zstd_layer], "etc/passwd")).as_deref(),
        Some("zstdours")
    );

    // a zstd layer of several concatenated frames (as zstd:chunked produces)
    // is read as one stream
    let chunked_tar = tar_of(
        vec![Entry::file("etc/passwd", 0o644, 7, &b"chunked"[..])],
        0,
    )
    .unwrap();
    let split = chunked_tar.len() / 2;
    let mut chunked_blob = zstd::stream::encode_all(&chunked_tar[..split], 3).unwrap();
    chunked_blob.extend_from_slice(&zstd::stream::encode_all(&chunked_tar[split..], 3).unwrap());
    let chunked_digest = Digest::of(&chunked_blob);
    layout
        .add_blob(&chunked_digest, &mut &chunked_blob[..])
        .unwrap();
    let chunked = Descriptor::new(
        LAYER_ZSTD_MEDIA_TYPE,
        chunked_digest,
        chunked_blob.len() as u64,
    );
    assert_eq!(
        text(read(&[bottom, chunked], "etc/passwd")).as_deref(),
        Some("chunked")
    );
}

#[test]
fn an_owner_that_is_a_name_is_the_number_the_image_says() {
    let passwd = b"root:x:0:0:root:/root:/bin/sh\n# a comment\n\nwww:x:33:34::/var/www:/bin/false\n+::::::\nwww:x:99:99:::\nnobody:*:65534:65534\r\nbig:x:4294967295:1::\n";
    let group = b"root:x:0:\nwheel:x:10:alice,bob\nwww-data:x:34:\nwheel:x:11:\n";
    let owners = Owners::new(Some(passwd), Some(group)).unwrap();
    assert_eq!(owners.uid("www").unwrap(), 33);
    assert_eq!(owners.uid("nobody").unwrap(), 65534);
    assert_eq!(owners.uid("big").unwrap(), u32::MAX);
    assert_eq!(owners.gid("wheel").unwrap(), 10);
    assert_eq!(owners.gid("www-data").unwrap(), 34);
    assert_eq!(owners.uid("alice").unwrap_err().code(), "unknown-user");
    assert_eq!(owners.uid("").unwrap_err().code(), "unknown-user");
    assert_eq!(owners.uid("+").unwrap_err().code(), "unknown-user");
    // a user is not a group, and a group is not a user
    assert_eq!(owners.gid("www").unwrap_err().code(), "unknown-group");
    assert_eq!(owners.uid("wheel").unwrap_err().code(), "unknown-user");

    // root is 0, whatever the image says and whether it says anything
    let odd = Owners::new(Some(b"root:x:5:5::/:\n"), Some(b"root:x:7:\n")).unwrap();
    assert_eq!((odd.uid("root").unwrap(), odd.gid("root").unwrap()), (0, 0));
    let nothing = Owners::new(None, None).unwrap();
    assert_eq!(
        (nothing.uid("root").unwrap(), nothing.gid("root").unwrap()),
        (0, 0)
    );
    assert_eq!(nothing, Owners::default());
    // any other name is no number where the image has no such file
    assert_eq!(nothing.uid("www").unwrap_err().code(), "no-passwd");
    assert_eq!(nothing.gid("wheel").unwrap_err().code(), "no-group");
    let users_only = Owners::new(Some(passwd), None).unwrap();
    assert_eq!(users_only.uid("www").unwrap(), 33);
    assert_eq!(users_only.gid("wheel").unwrap_err().code(), "no-group");
    let empty_files = Owners::new(Some(b""), Some(b"")).unwrap();
    assert_eq!(empty_files.uid("www").unwrap_err().code(), "unknown-user");
    assert_eq!(
        empty_files.gid("wheel").unwrap_err().code(),
        "unknown-group"
    );

    // a file with a line that is not one
    for bad in [
        &b"www\n"[..],
        b"www:x\n",
        b"www:x:abc:1\n",
        b"www:x:-1:1\n",
        b"www:x:4294967296:1\n",
        b":x:1:1\n",
        b"www:x::1\n",
        b"\xff\xfe:x:1:1\n",
    ] {
        assert_eq!(
            Owners::new(Some(bad), None).unwrap_err().code(),
            "invalid-passwd",
            "{bad:?}"
        );
        assert_eq!(
            Owners::new(None, Some(bad)).unwrap_err().code(),
            "invalid-group",
            "{bad:?}"
        );
    }

    // read out of an image: what its layers have at etc/passwd and
    // etc/group
    let made = empty();
    let base = foreign(
        &made.layout,
        &[("etc/passwd", Some(passwd)), ("etc/group", Some(group))],
        true,
    );
    let image = image_of(&made.layout, std::slice::from_ref(&base));
    assert_eq!(Owners::of_image(&made.layout, &image).unwrap(), owners);
    let top = foreign(&made.layout, &[("etc/.wh.group", Some(b""))], false);
    let image = image_of(&made.layout, &[base, top]);
    assert_eq!(Owners::of_image(&made.layout, &image).unwrap(), users_only);
    let bare = image_of(&made.layout, &[]);
    assert_eq!(Owners::of_image(&made.layout, &bare).unwrap(), nothing);
}

#[test]
fn whiteouts_hide_entries_from_layers_below() {
    let made = empty();
    let layout = &made.layout;

    // tar representation: mode 0, owner 0:0, empty regular file
    let bytes = tar_of(
        vec![
            Entry::whiteout("etc/group"),
            Entry::whiteout("top"),
            Entry::opaque("opt/tool"),
            Entry::file("opt/tool/new", 0o644, 3, &b"new"[..]),
            Entry::whiteout("etc/replaced"),
            Entry::file("etc/replaced", 0o644, 4, &b"here"[..]),
        ],
        1_700_000_000,
    )
    .unwrap();
    let found = read_back(&bytes);
    let paths: Vec<&str> = found.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            ".wh.top",
            "etc/",
            "etc/.wh.group",
            "etc/.wh.replaced",
            "etc/replaced",
            "opt/",
            "opt/tool/",
            "opt/tool/.wh..wh..opq",
            "opt/tool/new",
        ]
    );
    for wh in [
        ".wh.top",
        "etc/.wh.group",
        "etc/.wh.replaced",
        "opt/tool/.wh..wh..opq",
    ] {
        let entry = found.iter().find(|e| e.0 == wh).unwrap();
        assert_eq!(entry.1, 'f', "{wh}");
        assert_eq!(entry.2, 0, "{wh} mode");
        assert_eq!(entry.3, (0, 0), "{wh} owner");
        assert_eq!(entry.4, 1_700_000_000, "{wh} mtime");
        assert!(entry.6.is_empty(), "{wh} empty");
    }

    // root opaque whiteout
    let root_opq = tar_of(
        vec![
            Entry::opaque(""),
            Entry::file("keep", 0o644, 4, &b"keep"[..]),
        ],
        0,
    )
    .unwrap();
    let root_found = read_back(&root_opq);
    assert_eq!(
        root_found
            .iter()
            .map(|e| e.0.as_str())
            .collect::<Vec<&str>>(),
        vec![".wh..wh..opq", "keep"]
    );

    // round-trip through read_file across layers
    let lower = layout
        .add_layer(
            vec![
                Entry::file("top", 0o644, 3, &b"old"[..]),
                Entry::file("etc/group", 0o644, 5, &b"group"[..]),
                Entry::file("etc/replaced", 0o644, 3, &b"old"[..]),
                Entry::file("etc/kept", 0o644, 4, &b"kept"[..]),
                Entry::file("opt/tool/old", 0o644, 3, &b"old"[..]),
            ],
            &LayerOptions::default(),
        )
        .unwrap();
    let upper = layout
        .add_layer(
            vec![
                Entry::whiteout("top"),
                Entry::whiteout("etc/group"),
                Entry::whiteout("etc/replaced"),
                Entry::file("etc/replaced", 0o644, 4, &b"here"[..]),
                Entry::opaque("opt/tool"),
                Entry::file("opt/tool/new", 0o644, 3, &b"new"[..]),
            ],
            &LayerOptions::default(),
        )
        .unwrap();
    let image = image_of(layout, &[lower.descriptor.clone(), upper.descriptor]);
    let read = |path: &str| {
        layout
            .read_file(&image, path, 1024)
            .unwrap()
            .map(|b| String::from_utf8(b).unwrap())
    };
    assert_eq!(read("top"), None);
    assert_eq!(read("etc/group"), None);
    assert_eq!(read("etc/replaced").as_deref(), Some("here"));
    assert_eq!(read("etc/kept").as_deref(), Some("kept"));
    assert_eq!(read("opt/tool/old"), None);
    assert_eq!(read("opt/tool/new").as_deref(), Some("new"));

    // root opaque hides everything below, keeps same-layer entries
    let cleared = layout
        .add_layer(
            vec![
                Entry::opaque(""),
                Entry::file("fresh", 0o644, 5, &b"fresh"[..]),
            ],
            &LayerOptions::default(),
        )
        .unwrap();
    let cleared_image = image_of(layout, &[lower.descriptor, cleared.descriptor]);
    assert_eq!(
        layout.read_file(&cleared_image, "etc/kept", 1024).unwrap(),
        None
    );
    assert_eq!(
        layout
            .read_file(&cleared_image, "fresh", 1024)
            .unwrap()
            .as_deref(),
        Some(&b"fresh"[..])
    );

    // raw .wh. entries are still refused, and invalid whiteout paths are refused
    assert_eq!(
        code(vec![Entry::file("etc/.wh.group", 0o644, 0, &b""[..])]),
        "invalid-entry"
    );
    assert_eq!(code(vec![Entry::whiteout("")]), "invalid-entry");
    assert_eq!(code(vec![Entry::whiteout("/etc/a")]), "invalid-entry");
    assert_eq!(code(vec![Entry::whiteout("etc/.wh.a")]), "invalid-entry");
    assert_eq!(code(vec![Entry::opaque("etc/")]), "invalid-entry");
    assert_eq!(code(vec![Entry::opaque("etc/.wh.a")]), "invalid-entry");
    assert_eq!(
        code(vec![Entry::whiteout("etc/a"), Entry::whiteout("etc/a")]),
        "duplicate-entry"
    );
    assert_eq!(
        code(vec![Entry::opaque("etc"), Entry::opaque("etc")]),
        "duplicate-entry"
    );
    assert_eq!(
        code(vec![
            Entry::file("etc", 0o644, 0, &b""[..]),
            Entry::opaque("etc"),
        ]),
        "not-a-directory"
    );
    assert_eq!(
        code(vec![
            Entry::file("etc", 0o644, 0, &b""[..]),
            Entry::whiteout("etc/a"),
        ]),
        "not-a-directory"
    );
}

#[test]
fn paths_resolve_symbolic_links_across_layers() {
    let made = empty();
    let layout = &made.layout;
    let long_target = format!("usr/share/{}", "long-segment/".repeat(9));
    let long_target = long_target.trim_end_matches('/');
    assert!(long_target.len() > 100);

    let base_layer = layout
        .add_layer(
            vec![
                Entry::directory("usr/bin", 0o755),
                Entry::directory("usr/lib", 0o755),
                Entry::symlink("bin", "usr/bin"),
                Entry::symlink("lib", "/usr/lib"),
                Entry::symlink("var/run", "/run"),
                Entry::symlink("usr/local/lib", "../../lib"),
                Entry::symlink("a", "b"),
                Entry::symlink("b", "c/d"),
                Entry::symlink("escape", "../../../etc"),
                Entry::symlink("rootlink", "/"),
                Entry::symlink("etc/os-release", "../usr/lib/os-release"),
                Entry::symlink("long", long_target),
                Entry::symlink("dir/sub/link", "target"),
            ],
            &LayerOptions::default(),
        )
        .unwrap();
    let base = image_of(layout, std::slice::from_ref(&base_layer.descriptor));
    let paths = Paths::of_image(layout, &base).unwrap();

    // parent resolution: follows parent symlinks, leaves leaf untouched
    assert_eq!(
        paths.resolve_parent("lib/libfoo.so").unwrap(),
        "usr/lib/libfoo.so"
    );
    assert_eq!(
        paths.resolve_parent("/lib/sub/a.so").unwrap(),
        "usr/lib/sub/a.so"
    );
    assert_eq!(paths.resolve_parent("bin/app").unwrap(), "usr/bin/app");
    assert_eq!(
        paths.resolve_parent("var/run/app.sock").unwrap(),
        "run/app.sock"
    );
    assert_eq!(
        paths.resolve_parent("usr/local/lib/x.so").unwrap(),
        "usr/lib/x.so"
    );
    assert_eq!(paths.resolve_parent("a/file").unwrap(), "c/d/file");
    assert_eq!(paths.resolve_parent("escape/hosts").unwrap(), "etc/hosts");
    assert_eq!(paths.resolve_parent("rootlink/app").unwrap(), "app");
    assert_eq!(
        paths.resolve_parent("long/file").unwrap(),
        format!("{long_target}/file")
    );
    assert_eq!(
        paths.resolve_parent("etc/os-release").unwrap(),
        "etc/os-release"
    );
    assert_eq!(paths.resolve_parent("lib").unwrap(), "lib");

    // full resolution: follows leaf symlinks too (used for directories)
    assert_eq!(paths.resolve("lib").unwrap(), "usr/lib");
    assert_eq!(paths.resolve("/bin").unwrap(), "usr/bin");
    assert_eq!(
        paths.resolve("etc/os-release").unwrap(),
        "usr/lib/os-release"
    );
    assert_eq!(paths.resolve("rootlink").unwrap(), "");
    assert_eq!(paths.resolve("long").unwrap(), long_target);

    // upper layer mutations: whiteout, opaque, directory replacing symlink,
    // file replacing directory containing symlink, and whiteout + re-add
    let upper_layer = layout
        .add_layer(
            vec![
                Entry::whiteout("bin"),
                Entry::opaque("var"),
                Entry::directory("lib", 0o755),
                Entry::file("dir", 0o644, 4, &b"file"[..]),
                Entry::whiteout("a"),
                Entry::symlink("a", "replaced"),
            ],
            &LayerOptions::default(),
        )
        .unwrap();
    let stacked = image_of(layout, &[base_layer.descriptor, upper_layer.descriptor]);
    let stacked_paths = Paths::of_image(layout, &stacked).unwrap();
    assert_eq!(stacked_paths.resolve_parent("bin/app").unwrap(), "bin/app");
    assert_eq!(stacked_paths.resolve("lib").unwrap(), "lib");
    assert_eq!(
        stacked_paths.resolve_parent("var/run/app.sock").unwrap(),
        "var/run/app.sock"
    );
    assert!(!stacked_paths.links().contains_key("dir/sub/link"));
    assert_eq!(stacked_paths.resolve("a").unwrap(), "replaced");

    // loops and errors
    let loops = Paths::new(BTreeMap::from([
        ("self".to_string(), "self".to_string()),
        ("x".to_string(), "y".to_string()),
        ("y".to_string(), "x".to_string()),
    ]))
    .unwrap();
    assert_eq!(loops.resolve("self").unwrap_err().code(), "symlink-loop");
    assert_eq!(
        loops.resolve_parent("x/file").unwrap_err().code(),
        "symlink-loop"
    );
    assert_eq!(paths.resolve("").unwrap_err().code(), "invalid-entry");
    assert_eq!(paths.resolve("a/../b").unwrap_err().code(), "invalid-entry");
    assert_eq!(paths.resolve("a/").unwrap_err().code(), "invalid-entry");
    assert_eq!(
        Paths::new(BTreeMap::from([("/bad".to_string(), "x".to_string())]))
            .unwrap_err()
            .code(),
        "invalid-entry"
    );
    assert_eq!(
        Paths::new(BTreeMap::from([("ok".to_string(), "".to_string())]))
            .unwrap_err()
            .code(),
        "invalid-entry"
    );
    let index = layout.add_index(&[]).unwrap();
    assert_eq!(
        Paths::of_image(layout, &index.digest).unwrap_err().code(),
        "invalid-manifest"
    );
}
