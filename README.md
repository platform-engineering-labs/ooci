# ooci

OCI images in object stores: publish and pull without a registry server. A Rust library.

> **Status:** under active development, and not released yet. The API may still change.

The objects of a store are laid out as the paths of the OCI distribution API, so a store that
is served over HTTPS is a registry that Docker, podman, containerd, skopeo and crane pull from,
with nothing running. ooci reads the same objects straight from the bucket.

The rules are in [Design.md](Design.md), and the cases every implementation must agree on are
in [testdata/vectors](testdata/vectors). What is decided and not built yet is in
[docs/Plan.md](docs/Plan.md).

## What works now

- **Names and references:** `publisher/repo/image`, where the publisher is a domain, with a
  tag or a digest.
- **Manifests and indexes,** OCI's and Docker's, kept and written as the bytes they were read
  as.
- **An OCI image layout** on a filesystem: made, opened, read and added to.
- **Publishing** an image from a layout to a store: blobs, then manifests, then the tag, with
  nothing sent that the store already has, and the list of the image's tags kept in step.
- **Pulling** an image from a store into a layout, whole or for chosen platforms, with every
  manifest and blob checked against its digest and its size, and within limits on how much
  an image may make a pull fetch.
- **Signing and verifying.** A signature is a Notary Project signature, made with an
  [opki](https://github.com/platform-engineering-labs/opki) signer and kept beside the image,
  so the stock `notation` verifies it. Who may sign an image is its publisher: an image is
  verified against the trust of the domain its name begins with, with no trust policy to
  write. An image is moved through a layout with its signatures, and verified there with no
  store.
- **Stores:** a directory and memory always; S3, Google Cloud Storage and Azure Blob Storage
  to publish to and pull from, and HTTPS to pull from, each behind a feature.

Not built yet: packing layers from files, adding a platform to an index that is published,
and copying blobs between images inside a store.

## Stores

A registry is named by the URL of its store, which is the URL of what holds `v2/`. Stores are
read and written through [ostore](https://github.com/platform-engineering-labs/ostore):

| URL | Store | Feature |
|---|---|---|
| `s3://bucket/path` | a bucket of AWS S3 | `s3` |
| `gs://bucket/path` | a bucket of Google Cloud Storage | `gcs` |
| `az://account/container/path` | a container of Azure Blob Storage | `azure` |
| `https://host/path` | a server, which is pulled from and not published to | `https` |
| `file:///path`, or a path | a directory | always there |

No feature is on by default, and nothing is compiled for a store that is not asked for. The
feature `dns` is for verifying against what a publisher has in DNS: it brings opki's
resolver.

```toml
[dependencies]
ooci = { git = "https://github.com/platform-engineering-labs/ooci", features = ["s3"] }
```

## Use

```rust
use ooci::{Layout, Limits, Local, Platform, Platforms, Reference, Registry};

fn main() -> ooci::Result<()> {
    let registry = Registry::open("s3://my-bucket/registry")?;
    let reference: Reference = "acme.com/tools/app:1.2.0".parse()?;

    // publish the image named `app` in an OCI image layout on disk
    let built = Layout::open("build/app")?;
    let published = registry.publish(&built, Local::Named("app"), &reference)?;
    println!("{reference} is {}", published.digest);

    // pull it into another layout: all of it, or the platforms that are wanted
    let pulled = Layout::create("pulled/app")?;
    registry.pull(&reference, &Platforms::All, &pulled)?;
    let arm64 = Platforms::Only(vec![Platform::new("linux", "arm64")]);
    registry.pull(&reference, &arm64, &pulled)?;
    // a pull fetches no more than its limits allow: these, where none are said
    let limits = Limits::default();
    registry.pull_within(&reference, &Platforms::All, &pulled, &limits)?;

    // the same store, read over HTTPS where something serves it
    let public = Registry::open_source("https://registry.example")?;
    for tag in public.tags(reference.name())? {
        println!("{tag}");
    }
    Ok(())
}
```

### Signing and verifying

```rust
use ooci::{PullOptions, Layout, Reference, Registry, Signer, Trust};
use time::OffsetDateTime;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let reference: Reference = "acme.com/tools/app:1.2.0".parse()?;
    let now = OffsetDateTime::now_utc();

    // sign, with a signer of acme.com's opki PKI: its key, which is ECDSA P-256, and
    // its certificate, its issuer's and the root's, one after another
    let key = std::fs::read_to_string("pki/signers/images.key.pem")?;
    let chain = std::fs::read_to_string("chain.pem")?;
    let registry = Registry::open("s3://my-bucket/registry")?;
    registry.sign(&reference, &Signer::from_pem(&key, &chain)?, now)?;

    // verify, against what acme.com has in DNS (the `dns` feature), or against a
    // snapshot of its trust that opki wrote: `Trust::snapshot`
    let public = Registry::open_source("https://registry.example")?;
    let verified = public.verify(&reference, &Trust::dns()?, now)?;
    for signature in &verified.signatures {
        println!("signed by {} of {}", signature.by.name(), signature.by.publisher);
    }

    // what was verified is a digest: pull the tag only if it is still that digest,
    // and take the signatures along
    let mut options = PullOptions::default();
    options.expect = Some(verified.descriptor.digest.clone());
    options.referrers = true;
    public.pull_with(&reference, &Layout::create("pulled/app")?, &options)?;
    Ok(())
}
```

An image has to be signed by its publisher: `acme.com/tools/app` by a signer whose
certificates are `acme.com`'s. The rules, and what is checked in what order, are in
[Design.md](Design.md#signatures).

With `notation`, the same signature is verified with the publisher's roots in a trust store,
which `opki dns resolve --roots-pem` writes.

Every error has a code, `Error::code()`, which does not change. They are listed in
[Design.md](Design.md#errors).

A store in a bucket drives its cloud's client on a runtime of its own. Do not call one from a
thread that is running asynchronous tasks: call it from a thread for blocking work.

## Serving a store

A store becomes a registry when something serves it over HTTPS at the top of a host: a CDN in
front of a bucket, or a web server over a directory. Then
`docker pull registry.example/acme.com/tools/app:1.2.0` reads what ooci published. What serves
it must do four things:

- **Answer each object with the media type it was written with.** ooci sets it on every
  object: a client does not take a manifest that comes as anything else. A directory keeps no
  media types, so a web server over one must say them itself: for a path under `manifests/`,
  the `mediaType` that the JSON has.
- **Answer `/v2/` with 200.** In a bucket, the object at the key `v2/` does that: publishing
  writes it if the store has none. A directory cannot hold such an object, so a web server
  over one must answer `/v2/` with 200 itself. `Registry::has_ping` says whether a store has
  it, or over HTTPS whether what serves the store answers.
- **Answer 404 for an object that is not there.** S3 answers 403 unless what reads the bucket
  may list it.
- **Compress nothing on the way.** Turn compression off for the distribution or the server.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test                    # a directory and memory
cargo test --all-features     # and over HTTP, from a server of the test's own
```

The test vectors are written by the tests. After changing a case, write them again:

```sh
cargo test --test vectors -- --ignored regenerate_vectors
cargo test --test envelopes -- --ignored regenerate_vectors
```

The envelopes are signed with keys that are made by the test and kept nowhere, so that file
is other bytes each time it is written. `testdata/notation` holds a signature that the stock
`notation` 1.3.2 made, with the certificates of its signer and no key.

The test that reaches S3 is ignored unless it is asked for. It takes a place it may write to,
uses a path of its own under it, and deletes what it wrote. It asks the `aws` command what S3
has for each object's `Cache-Control`:

```sh
OOCI_S3_TEST=s3://bucket/path cargo test --features s3 --test s3 -- --ignored
```

`spikes/static-store` has the scripts of the experiment that showed the layout with real
clients: see [docs/Plan.md](docs/Plan.md).

## License

[Apache-2.0](LICENSE)
