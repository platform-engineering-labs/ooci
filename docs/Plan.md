# Plan

What ooci is to do, what is proposed for each part, and what is still to be decided. A proposal
is marked **Proposed** until it is agreed, and then **Decided** with the day.

This is the record of the decisions and of how each was come to. The rules of what is built are
in [Design.md](../Design.md), which is what another implementation follows.

## Status

Given 2026-12-31.

- **Built:** names and references, digests, manifests and indexes, the OCI image layout, the
  layout of the store, publishing from a layout, pulling into one within limits on how much
  is fetched, the list of tags, and the object at the key `v2/`, which ostore holds as an
  object that is named as a folder. A directory cannot hold it: what serves one answers
  `/v2/` itself.
- **Built:** signing and verifying, with `referrers/sha256:<hex>` and the tag `sha256-<hex>`,
  and moving an image through a layout with what refers to it. An image is verified against
  a snapshot of its publisher's trust, against its roots alone, or against what it has in
  DNS. It waits on two functions that were added to opki and are not released:
  `verify_chain` and `Certificate::verify_signature`.
- **Built:** building. A layer from entries, which is the same bytes for the same entries;
  owners that are names, from the image's own `/etc/passwd` and `/etc/group`; an image from
  layers and a configuration, on a base image or on none; an index of several platforms; a
  platform added to a tag in a store, on a condition; a layout as a tar; and blobs copied in
  the store when an image is published.
- **Not built:**
  - a timestamp of a timestamping authority, and signatures in COSE;
  - layers compressed with zstd, made or read.
- **Open, for the design of Orbital's side:** what a caller that has a list of package files,
  with their owners and their modes, still lacks for an image that runs on a base image.
  Found 2026-12-31, when building was built.
  - **Directories of a base that are symbolic links.** Where a base has `lib` as a link to
    `usr/lib`, and a package lists `lib/libfoo.so`, the new layer has a directory `lib`. A
    directory takes the place of a link when an image is unpacked, so the base's `lib` is
    gone, and with it everything that was found through it. ooci refuses what is in a link
    only inside one layer: across layers it does not look. Whoever hands ooci entries must
    first see where each path leads in the base, and hand over the path it leads to.
  - **Whiteouts.** A layer that is made here cannot take away what a layer below has: a name
    that begins `.wh.` is refused. So a package that is upgraded on a base cannot have the
    files of its old version taken away, and nothing of a base can be left out.
  - **Extended attributes and devices.** A layer has neither. File capabilities are an
    extended attribute, so a program that needs one, as one that binds a low port without
    being root, cannot be given it. Nor can a device, a pipe or a socket be made.
  - **Who writes a merged `/etc/passwd`.** ooci says which number a name is from the bytes of
    a `/etc/passwd` and a `/etc/group`: the base's, or the caller's. Where a package adds a
    user, somebody must add the line to the base's file and put the whole file in a layer.
    ooci does neither, and which side does is not decided.

## What it is to do

Given 2026-12-31.

- **Publish and pull OCI images to and from object stores directly**, with no registry server.
  S3 first, then Google Cloud Storage and Azure Blob Storage.
- **Images are named as Orbital names things:** `publisher/repo_name/image_name`, where the
  publisher is a domain.
- **A store that is served over HTTPS can be pulled from over HTTPS.**
- **Images are signed with the CNCF standard, with opki keys,** and verified with opki.
- A Rust library first. Whether it is ported to Go is decided when it is done.

Still open, given the same day:

- How images are built, the goal being to build one from a Treefile: where that lives, and
  whether this library only orchestrates it.
- Whether an image is built to the filesystem only, or through backends such as Apple's
  `container`.
- Orbital should be able to use this library for everything it does with containers.

## The store: Decided 2026-12-31

**The objects are laid out as the OCI distribution API's paths**, so that a store served over
HTTPS is a registry that any OCI client can pull from, with nothing running:

```
v2/                                                   answers 200
v2/<publisher>/<repo>/<image>/manifests/<tag>         a manifest or an index
v2/<publisher>/<repo>/<image>/manifests/sha256:<hex>
v2/<publisher>/<repo>/<image>/blobs/sha256:<hex>
v2/<publisher>/<repo>/<image>/tags/list
v2/<publisher>/<repo>/<image>/referrers/sha256:<hex>
```

So `docker pull registry.example/acme.com/tools/app:1.2.0` reads the same objects that ooci
reads from `s3://bucket/…` or from `https://registry.example/…`.

- A publisher is a domain, and a name in OCI may have dots in it, so the name is the name.
- **What a static store cannot do, and what is done about each:**
  - **A manifest must be served with its media type.** It is set on the object when it is
    written.
  - **There is no choosing by `Accept`.** A tag is one object: an image index where there is
    more than one platform, which every current client takes.
  - **`tags/list` and `referrers/…` are files,** written when an image or a signature is
    published. Two publishers at once are held apart by conditional writes where the store has
    them. A signature is also tagged `sha256-<hex>`, which is what clients fall back to where
    the referrers path is not there.
  - **Blobs are not shared between images,** since a blob's path has the image's name in it.
    Decided 2026-12-31: that is left so, and there is no pool of blobs. Versions of one image
    share what they have in common, since they are under one name. When an image is
    published, a blob that another image in the store has is copied there by the store
    itself and is not sent again: which images are looked in is what the publisher names, at
    first. That is to be built after the rest, and changes nothing that is stored.
  - **`v2/` must be at the top of the host.** So a registry is a host of its own, or the top
    of one, and not a path under another site.
  - **There is no authentication** beyond what the store or what serves it has.
- **Shown 2026-12-31,** with the files of a signed image of seventeen manifests behind a file
  server that does what an object store does: each object as it is with its media type, no
  `Docker-Content-Digest`, no choosing by `Accept`. What was used is in `spikes/static-store`.
  - **Docker 29, podman, containerd 2.1 (`ctr`), skopeo and crane each pull it,** by tag and
    by digest, and take the manifest of their own platform from the index. Docker and podman
    ran it. `skopeo copy --all` took every platform.
  - **`tags/list` as a file is read** by skopeo and crane.
  - **`notation` verifies the signature** from `referrers/<digest>` as a file, and, where that
    path is not there, from the tag `sha256-<hex>`. So both are written.
  - **`/v2/` must answer 200.** Docker and containerd pull where it answers 404 or 403:
    podman and crane do not.
- **Shown 2026-12-31 with a bucket:** the same files as objects in a private S3 bucket, each
  with its media type, behind CloudFront over HTTPS, which reads the bucket by origin access
  control. Docker, podman, containerd, skopeo and crane pull from it, and `notation`
  verifies the signature.
  - **An object at the key `v2/`, of `{}`, answers `/v2/` with 200.** No rule rewrites it.
  - **Nothing is encoded on the way** where compression is off for the distribution: a
    manifest that is asked for with `Accept-Encoding: gzip` comes as it was written.
  - **What is not there is 404** where what serves the bucket may list it. Without that, S3
    answers 403 for a missing object, which a client does not take for missing.
  - A range of a blob is answered.
- **Shown 2026-12-31 with what ooci publishes:** an index of two platforms published to a
  bucket of S3 has each object under its key with its media type and its `Cache-Control`, the
  object at `v2/` among them, is pulled back as the bytes it was, and is not sent again when
  it is published again. A
  directory that ooci publishes to has the files, and the media types, that the file server of
  `spikes/static-store` served to the clients above: a test holds the two to be the same.
- **Shown 2026-12-31 with what ooci published:** a real image of eighteen manifests,
  published by ooci to the bucket from an OCI image layout, is pulled through the CDN by
  Docker, podman, containerd, skopeo and crane, and by ooci itself over HTTPS, which gets
  back the blobs it sent. With no object at `v2/`, publishing wrote it, and `/v2/` went from
  404 to 200. A second tag was added to `tags/list`. `examples/ooci.rs` is what published.
- The other layout, the OCI image layout (`index.json` and `blobs/sha256/<hex>`), is read by
  no client over HTTPS. It is what an image is written as on a filesystem: see building.

### What others have shown

Others serve images from a bucket with this same layout, each with the digest's colon kept in
the key: [registrish](https://github.com/jpetazzo/registrish),
[a registry on S3](https://ochagavia.nl/blog/using-s3-as-a-container-registry/), and
[one on Cloudflare R2](https://altinity.com/blog/global-resilient-and-cheap-circumvent-docker-hub-limitations-with-your-own-r2-container-registry).
Each uploads with `skopeo` and `rclone`, and each tested `docker pull` alone.

- **The media type of a manifest is the one thing all of them had to get right.**
- **`/v2/` had to be made to answer 200 on Cloudflare,** with a rule, and
  `Docker-Distribution-API-Version` was added to what is under it. Whether an object at the key
  `v2/` does as well on S3 behind a CDN is to be shown.
- **Nothing may be encoded on the way:** on Cloudflare `Content-Encoding` was taken off
  manifests and blobs. What serves a store must not compress them.
- **A client asks for a tag with HEAD and reads `Docker-Content-Digest`;** without it, it gets
  the manifest and takes its digest itself. An object store does not send that header.
- **None of them has** a list of tags, signatures or what refers to an image, anything that
  holds two publishers apart, or a pull by containerd or podman. Those are for ooci to show.

## Signing: Decided 2026-12-31

**A signature is a Notary Project signature**, which is the CNCF's: an X.509 chain signs a
payload that names the manifest's digest, and it is stored in the registry as an artifact
whose `subject` is the image. opki is an X.509 PKI, so the two fit.

- **Who may sign an image is its publisher.** The image `acme.com/tools/app` is verified
  against the roots that `acme.com` publishes in DNS, which opki resolves. No trust policy is
  written by hand: the name says whose signature is wanted.
- **The stock `notation` command verifies the same signature,** given the publisher's roots,
  which `opki dns resolve --roots-pem` already writes.
- **The standard allows ECDSA and RSASSA-PSS, and neither Ed25519 nor RSA PKCS #1 v1.5.**
  opki's keys are Ed25519 where nothing is said, ECDSA P-256, or RSA PKCS #1 v1.5. So an
  image is signed with an ECDSA P-256 signer, which opki has today, unless opki is given PSS.
- **Shown 2026-12-31, with `notation` 1.3.2 and certificates opki made:** an ECDSA P-256
  signer under an Ed25519 issuer and an Ed25519 root signs, and verifies at the `strict`
  level with that root trusted. So does a chain that is ECDSA throughout. An Ed25519 signer is
  refused when it signs: `unsupported public key type`. With another root trusted, neither
  signature verifies. So **a publisher keeps its roots and issuers, and what it has
  published in DNS, and adds one ECDSA P-256 signer for images.** opki's certificates are
  taken as they are.
- **A timestamp from a timestamping authority is a part of its own, to be built** (decided
  2026-12-31). The standard has it as optional, and ooci neither writes one nor takes a
  signature that has one. Without one, the stock `notation` verifies a signature only while
  every certificate of its chain is valid, and an opki signer is valid for a year where
  nothing else is said: ooci's own verifying, against what a publisher has in DNS or a
  snapshot of it, judges a certificate at the time of signing and so goes on verifying.
- To be checked: that opki's signer certificates mark key usage critical, which the standard
  requires, and that opki's library signs the bytes of a JWS as well as a digest.
- **Checked 2026-12-31:** opki's library signs the bytes of a JWS: `SigningKey::sign` gives the
  64 bytes `r || s` that ES256 is. A signature that `notation` 1.3.2 made with an opki signer
  is verified by ooci: it is a fixture of the tests. What ooci signs is in the form `notation`
  reads, and is listed beside what `notation` wrote in the same index.
- **How a signer's chain is found** (decided 2026-12-31): by the id of its key in the
  publisher's trust, as opki finds one, and not by the certificates the signature carries,
  which are not signed. They say which key signed and nothing more. With a publisher's roots
  alone, as `notation` has them, the certificates below the root are the signature's, and
  every one of them must then be valid when the image is verified. The rules are in
  `Design.md`.

## Building: Decided 2026-12-31

**An image built from a Treefile runs no commands**, so building one needs no container
runtime and no backend: it is files, packed.

- **ooci packs:** it takes a directory, or several as layers, with the image's configuration,
  and writes layers, a config, a manifest and an index, to an OCI image layout on the
  filesystem or straight to a store. It reads and writes that layout, pulls a base image
  where one is asked for, and knows nothing of Treefiles.
- **Orbital builds:** it applies a Treefile to an empty root for the image's platform, and
  hands the root to ooci. Orbital depends on ooci, and ooci does not depend on Orbital.
- **An image of several platforms** (decided 2026-12-31) is built on one machine with nothing
  emulated, since nothing is run: for each platform Orbital applies the Treefile to a root of
  that platform and ooci packs it, and the tag is an index of them. Where each platform is
  built by a runner of its own, ooci adds a platform to the tag's index, with a conditional
  write so that two runners do not each undo the other.
  - What a layer says of who owns a file, and its mode, is what the package says and not
    what is on disk: Orbital hands ooci entries, and building needs no root.
  - An owner that is a name is a number in a layer. `root` is 0. Any other is what the
    image's own `/etc/passwd` and `/etc/group` say it is, where a package of the image has
    them: where none has, or the name is not in them, the image is not built. Decided
    2026-12-31.
- **A layer for each package** is worth looking at: a package's files are the same in every
  image that has it, so images would share most of their blobs.
- **Docker, podman and Apple's `container` are where an image is run,** and each loads an OCI
  image layout as a tar. So ooci writes that tar, and has no backend of its own.

## The crate

- Features for each store, as Orbital has: nothing is compiled for a store that is not asked
  for.
- **The stores are a crate of their own, `ostore`** (decided 2026-12-31): what Orbital has
  for S3, GCS, Azure, HTTPS and a filesystem, taken out of it, with what ooci needs added: a
  media type on what is written, a copy inside the store, and a read from an offset. ooci
  uses it from the start, and Orbital is moved to it after, as a change of its own that
  changes nothing it does.
- Errors have codes, and what is to hold in a Go port is held by test vectors, as the other
  projects do.
