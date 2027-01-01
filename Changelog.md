# Changelog

Notable changes to ooci, newest first. Versions follow [semantic versioning](https://semver.org); while
the version is 0.x, a minor release may change the API.

## v0.1.1 - 2027-01-01

- **ostore is v0.1.1**, which puts five things right in the stores beneath a registry.
  Credentials that are named and cannot be got are an error when a registry is opened, where
  the registry was read as anybody may read it before, and an image that was there was said
  not to be. A listing that fails part of the way is an error and not a short list. A tag or
  a list that is written on a condition to a bucket that is gone is an error, where it was
  taken for another writer and tried again. An error from reading says which object it was
  and how much had been read. Nothing of ooci's own changed.

## v0.1.0 - 2026-12-31

- **Whiteouts in layers:** `Entry::whiteout` hides a path from lower layers (`.wh.<name>`)
  and `Entry::opaque` hides everything below a directory (`.wh..wh..opq`), while raw `.wh.*`
  names in regular entries remain refused.
- **Base-image symlink resolution:** `Paths::of_image` scans an image's layers once (respecting
  whiteouts, opaque directories and replacements) and provides `Paths::resolve_parent` and
  `Paths::resolve` (capped at `SYMLINK_MAX` = 40 with `Error::SymlinkLoop` / `symlink-loop`).
- **Zstd-compressed layers:** `Compression::Zstd` and `LAYER_ZSTD_MEDIA_TYPE` write layers
  compressed with zstd (`application/vnd.oci.image.layer.v1.tar+zstd`), and `Layout::layer`
  and `Layout::read_file` read zstd layers (including concatenated frames).
- **How a store is served in AWS, Google Cloud and Azure** is in `docs/Serving.md`, as each
  was set up and pulled from with Docker, podman, containerd, skopeo, crane and Apple's
  `container`.
- **The metadata a manifest's digest is written as is `dockercontentdigest`**, one word, so
  that it is one name in every store and a rule in front of any of them can name it.
- **Names and references:** `Name`, which is `publisher/repo/image` with a domain for its
  publisher, and `Reference`, which is a name with a `Tag` or a `Digest`. A name alone is the
  tag `latest`. A tag of the form `sha256-<hex>`, with nothing after it or with `.` and
  anything, is kept for what refers to an image.
- **Digests:** `Digest`, which is SHA-256 and nothing else, and `Hasher`, which works one out
  as bytes pass.
- **Manifests and indexes:** `Document`, a manifest or an index kept as the bytes it was read
  as, with `Manifest`, `Index`, `Descriptor` and `Platform` read out of it. OCI's media types,
  and Docker's manifest and manifest list.
- **An OCI image layout:** `Layout`, which is made, opened, read and added to, with every blob
  checked against its digest as it is written.
- **A registry in a store:** `Registry`, over any store of
  [ostore](https://github.com/platform-engineering-labs/ostore)'s, laid out as the paths of
  the OCI distribution API.
  - `publish` sends an image from a layout: blobs, then manifests, then the tag, and nothing
    the store already has. Each object is written with its media type and its `Cache-Control`.
  - `publish` also writes the object at the key `v2/`, which answers `/v2/` where a bucket is
    served, if the store has none. A directory cannot hold it and is published to without
    it. `has_ping` says whether a store has it.
  - `pull` brings an image into a layout, whole or for the platforms that are chosen, and
    checks every manifest and blob against its digest and its size.
  - `pull_within` is `pull` within `Limits`: the bytes of one blob, the bytes fetched in all,
    and the number of objects. What a manifest says is counted before any blob is asked
    for, and a pull that would be more is `too-large`. `pull` has the limits of
    `Limits::default()`: 16 GiB a blob, and 64 GiB and 10 000 objects a pull.
  - `resolve` gives what a reference names, and `tags` the tags of an image. The list of tags
    is written on a condition, so that two publishers do not undo each other.
- **What refers to an image:** `Registry::referrers` and `Layout::referrers` list it. In a
  store it is an index at `referrers/sha256:<hex>`, and the same under the tag `sha256-<hex>`,
  written on a condition as the list of tags is. `pull_with` and `publish_with` take it
  along with an image, and `PullOptions::expect` holds a pull to a digest.
- **Signing and verifying:** a signature is a Notary Project signature, in a JWS envelope,
  by an [opki](https://github.com/platform-engineering-labs/opki) signer of ECDSA P-256.
  - `Registry::sign` signs an image that is in a store, with a `Signer`: a key and its chain.
  - `Registry::verify` and `Layout::verify_image` verify one against the trust of its
    publisher, the domain its name begins with, as a `Trust`: a snapshot, the roots alone,
    or a lookup in DNS with the feature `dns`. What they give says who signed, and which
    digest it is that was verified.
  - `verify_envelope` is the rule for one envelope, which the vectors in
    `testdata/vectors/envelopes.json` hold another implementation to.
  - The stock `notation` verifies what is signed, and what `notation` signed is verified.
- **Building:** an image is made from files, with no container runtime and no root.
  - `Layout::add_layer` makes a layer of `Entry`s: directories, files, symbolic links and hard
    links, each with the mode, the owner and the time the caller says. The tar is the same
    bytes for the same entries, and `write_layer` writes it to anything. `Entry::from_directory`
    makes entries of a directory on disk.
  - `Owners` says which number a user or a group of an image is, from its `/etc/passwd` and
    `/etc/group`, and `Layout::read_file` reads a file out of an image's layers.
  - `ImageBuilder` makes an image for one platform from layers and an `ImageConfig`, on a
    base image or on none, and `Layout::add_index` an index of several.
  - `Layout::save` writes a layout as a tar for `docker load`, `podman load` and Apple's
    `container image load`, and `Layout::load` reads one.
- **An index is written in one way:** `Layout::add_index` lists manifests in the order of
  their platforms, as `Registry::add_platform` does, so an index that is made in one go and
  one that is put together a platform at a time are one digest.
- **A tar for `docker load`:** `Layout::save_with` and `SaveOptions::docker` say which
  platform of an index Docker's own loader is to load.
- **Adding a platform to a tag:** `Registry::add_platform` publishes one platform's image and
  adds it to the index the tag is, on a condition, so that runners that each build one
  platform do not undo each other.
- **A manifest is written with its digest beside it:** every manifest and index, under a tag
  and under its digest, and every list of what refers to an image, has the metadata
  `dockercontentdigest`, which what serves a bucket can send as the header
  `Docker-Content-Digest` for a client that asks for it, as Apple's `container` does. A tag
  that lacks it is written again when its image is published again.
- **Platforms have a normal form,** which is containerd's: `arm64` and `arm64/v8` are one
  platform, `arm` is `arm/v7`, `amd64/v1` is `amd64`, and `aarch64` and `x86_64` are read as
  `arm64` and `amd64`. Platforms are compared in it, and written in it into a new index and a
  new configuration. `Platform::normalized` and `Platform::same`.
- **Copying blobs in a store:** with `PublishOptions::copy_from`, a blob that another image
  of the store has is copied there and not sent.
- **Stores** behind features, as ostore has them: `https` to pull from, and `s3`, `gcs` and
  `azure` to publish to and pull from. A directory and memory are always there.
- **Errors** have codes, listed in `Design.md`.
