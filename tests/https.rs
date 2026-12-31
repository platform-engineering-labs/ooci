//! A registry that is read over HTTP, from a server on this machine that
//! serves a directory as `spikes/static-store/serve.py` does: each file as
//! it is, with no `Docker-Content-Digest` and no choosing by `Accept`.

#![cfg(feature = "https")]

mod common;

use common::{arm64, blobs, multi, same_blobs};
use ooci::ostore::FsStore;
use ooci::{Layout, Local, Platforms, Reference, Registry};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

/// Serve the directory `root` at a port of this machine, and return the URL
/// of what holds `v2/`. Each request is put in `asked`, as its method and
/// its path.
fn serve(root: PathBuf, asked: Arc<Mutex<Vec<String>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (root, asked) = (root.clone(), asked.clone());
            thread::spawn(move || answer(stream, &root, &asked));
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn answer(stream: TcpStream, root: &Path, asked: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut stream = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (
            parts.next().unwrap().to_string(),
            parts.next().unwrap().to_string(),
        );
        let mut from = 0;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap();
            // `bytes=5-`, which is all that is asked for here
            if name.eq_ignore_ascii_case("range") {
                let range = value.trim().strip_prefix("bytes=").unwrap();
                from = range.strip_suffix('-').unwrap().parse::<usize>().unwrap();
            }
        }
        asked.lock().unwrap().push(format!("{method} {path}"));
        let file = root.join(path.trim_start_matches('/'));
        let (status, kind, data) = if path == "/v2/" {
            ("200 OK", "application/json".to_string(), b"{}".to_vec())
        } else if path.contains("..") || !file.is_file() {
            let gone = b"<Error><Code>NoSuchKey</Code></Error>".to_vec();
            ("404 Not Found", "application/xml".to_string(), gone)
        } else {
            let data = std::fs::read(&file).unwrap();
            let kind = if path.contains("/manifests/") {
                // as set on the object when it was written
                let document: serde_json::Value = serde_json::from_slice(&data).unwrap();
                document["mediaType"].as_str().unwrap().to_string()
            } else if path.contains("/tags/") {
                "application/json".to_string()
            } else {
                "application/octet-stream".to_string()
            };
            ("200 OK", kind, data)
        };
        let (status, range, body) = match from {
            0 => (status, String::new(), &data[..]),
            from => {
                let range = format!(
                    "Content-Range: bytes {from}-{}/{}\r\n",
                    data.len() - 1,
                    data.len()
                );
                ("206 Partial Content", range, &data[from..])
            }
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{range}\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        if method != "HEAD" {
            stream.write_all(body).unwrap();
        }
        stream.flush().unwrap();
    }
}

#[test]
fn an_image_is_pulled_over_http_from_what_serves_a_directory() {
    let (made, index, [arm, _]) = multi();
    let root = made.dir.path().join("store");
    let reference: Reference = "acme.com/tools/app:2.0".parse().unwrap();
    Registry::new(Box::new(FsStore::new(&root)))
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap();

    let asked = Arc::new(Mutex::new(Vec::new()));
    // the URL is of what holds v2/
    let registry = Registry::open_source(&serve(root, asked.clone())).unwrap();

    let (found, bytes) = registry.resolve(&reference).unwrap();
    assert_eq!(found, index);
    assert_eq!(
        bytes,
        std::fs::read(made.layout.blob_path(&index.digest)).unwrap()
    );
    let pinned: Reference = format!("acme.com/tools/app@{}", arm.digest)
        .parse()
        .unwrap();
    assert_eq!(registry.resolve(&pinned).unwrap().0, arm);

    let pulled = Layout::create(made.dir.path().join("pulled")).unwrap();
    let got = registry.pull(&reference, &Platforms::All, &pulled).unwrap();
    assert_eq!(got, index);
    same_blobs(&made.layout, &pulled);

    let only = Layout::create(made.dir.path().join("only")).unwrap();
    let wanted = Platforms::Only(vec![arm64()]);
    registry.pull(&reference, &wanted, &only).unwrap();
    assert_eq!(blobs(&only).len(), 5);

    let tags = registry.tags(reference.name()).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].as_str(), "2.0");

    // what is not there is not found, and nothing is written over HTTP
    let absent: Reference = "acme.com/tools/app:absent".parse().unwrap();
    assert_eq!(registry.resolve(&absent).unwrap_err().code(), "not-found");
    let other: Reference = "acme.com/tools/none".parse().unwrap();
    assert!(registry.tags(other.name()).unwrap().is_empty());
    let error = registry
        .publish(&made.layout, Local::Named("app"), &reference)
        .unwrap_err();
    assert_eq!(error.code(), "read-only");

    // every request was a GET of an object's key as it is written, with
    // the colon of a digest as a colon
    let asked = asked.lock().unwrap();
    assert!(
        asked
            .iter()
            .all(|request| request.starts_with("GET /v2/acme.com/tools/"))
    );
    let by_digest = format!("GET /v2/acme.com/tools/app/manifests/{}", arm.digest);
    assert!(asked.contains(&by_digest), "{asked:?}");
    drop(asked);

    // and whether what serves the store answers /v2/ is asked of it
    assert!(registry.has_ping().unwrap());
}
