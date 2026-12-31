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
- **Building an image from files,** with no container runtime and no root: a layer from
  entries, each a path with its mode and its owner as the caller says them; an image from
  layers and a configuration, on a base image or on none; an index of several platforms; and
  a layout as a tar for `docker load`, `podman load` and Apple's `container image load`. The
  same entries are the same bytes, whoever builds and when.
- **Adding a platform to a tag,** for where each platform is built by a runner of its own:
  two runners at once do not undo each other. `arm64` and `arm64/v8` are one platform, as
  containerd has it.
- **Blobs that another image of the store has are copied there** when an image is published,
  and are not sent.
- **Signing and verifying.** A signature is a Notary Project signature, made with an
  [opki](https://github.com/platform-engineering-labs/opki) signer and kept beside the image,
  so the stock `notation` verifies it. Who may sign an image is its publisher: an image is
  verified against the trust of the domain its name begins with, with no trust policy to
  write. An image is moved through a layout with its signatures, and verified there with no
  store.
- **Stores:** a directory and memory always; S3, Google Cloud Storage and Azure Blob Storage
  to publish to and pull from, and HTTPS to pull from, each behind a feature.

Not built yet: a timestamp of a timestamping authority for signatures, whiteouts in layers
that are made, and layers compressed with zstd.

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

### Building

```rust
use ooci::{Entry, ImageBuilder, ImageConfig, LayerOptions, Layout, Local, Owners, Platform, Registry};

fn main() -> ooci::Result<()> {
    let layout = Layout::create("build/app")?;

    // a layer from entries: what is said here is what the layer says, and nothing is
    // asked of a disk. A file is read when the layer is written, and is not held in memory.
    let app = std::fs::File::open("target/release/app")?;
    let size = app.metadata()?.len();
    let passwd = b"root:x:0:0::/root:/bin/sh\napp:x:1000:1000::/srv:/bin/false\n";
    let owners = Owners::new(Some(passwd), None)?;
    let entries = vec![
        Entry::file("usr/bin/app", 0o755, size, app),
        Entry::file("etc/passwd", 0o644, passwd.len() as u64, &passwd[..]),
        Entry::directory("srv", 0o750).owner(owners.uid("app")?, 0),
        Entry::symlink("usr/bin/run", "app"),
    ];
    let layer = layout.add_layer(entries, &LayerOptions::default())?;

    // an image for each platform, and an index of them
    let mut config = ImageConfig::default();
    config.entrypoint = Some(vec!["/usr/bin/app".to_string()]);
    let arm64 = ImageBuilder::new(Platform::new("linux", "arm64"))
        .layer(layer)
        .config(config)
        .build(&layout)?;
    let index = layout.add_index(&[arm64 /* , amd64 */])?;
    layout.set_ref("app", &index)?;

    // published once, or as a tar for whatever runs images
    let registry = Registry::open("s3://my-bucket/registry")?;
    registry.publish(&layout, Local::Named("app"), &"acme.com/tools/app:1.2.0".parse()?)?;
    layout.save(Some(Local::Named("app")), &mut std::fs::File::create("app.tar")?)?;
    Ok(())
}
```

- **On a base image:** `ImageBuilder::base` takes an image of the same layout, which may have
  been pulled into it. Its layers and its history come first, and its configuration is what
  the new one begins from. `Owners::of_image` reads its `/etc/passwd` and `/etc/group`.
- **From a directory:** `Entry::from_directory` makes entries of what a directory on disk
  has, with the owner the caller gives.
- **Where each platform is built by a runner of its own,** each calls
  `Registry::add_platform` with its image and the tag, and the tag ends up as an index of
  all of them. **Sign the tag when the last platform is in:** each one that is added makes a
  new index, and a signature of the index the tag was before is not a signature of it.
- **A blob that another image of the store has** is copied by the store and not sent, where
  `PublishOptions::copy_from` names that image.

- **A saved tar is an OCI image layout,** which Apple's `container image load` and
  `podman load` take, with one image or an index of several platforms. `docker load`, with
  Docker's classic image store, takes one image for one platform, and reads a list of its
  own: a tar of one image has it, and a tar of an index has it for the platform that
  `SaveOptions::docker` says. Without it Docker refuses the tar of an index.
- **An index is the same bytes however it is made:** `Layout::add_index` on one machine, and
  `Registry::add_platform` from several runners in any order, give one digest for the same
  manifests.

`examples/ooci.rs` does all of this from a command line: `build`, `index`, `add-platform`,
`save`, `publish`, `pull`, `sign` and `verify`.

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

And one thing more, which is optional: **answer a manifest with the header
`Docker-Content-Digest`.** Docker, podman, containerd, skopeo and crane do without it. Apple's
`container` refuses a registry that does not send it. A bucket cannot send that header, but
ooci writes every manifest with its digest as the metadata `dockercontentdigest`, and a
bucket sends an object's metadata back as a header of its own:

| Store | The header it sends |
|---|---|
| S3 | `x-amz-meta-dockercontentdigest` |
| Google Cloud Storage | `x-goog-meta-dockercontentdigest` |
| Azure Blob Storage | `x-ms-meta-dockercontentdigest` |

So one rule in what serves the bucket makes the header a client asks for. In a CDN in front of
S3: where a response has the header `x-amz-meta-dockercontentdigest`, send its value as
`Docker-Content-Digest` as well. The rule names the bucket's own header, so it is specific to
what is behind it. It has been shown in front of S3, with a function of the CDN, and in
front of Azure Blob Storage, with a rule of Front Door: Apple's `container` pulled and ran an
image that ooci published through each. Google Cloud's load balancer has no such rule.
[docs/Serving.md](docs/Serving.md) has how each cloud is set up, and what was shown. A store that an
earlier ooci published to has tags without the metadata: publishing an image again writes its
tag again with it, and a manifest under its digest is put right by deleting it and publishing
again.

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
