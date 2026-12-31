# Changelog

Notable changes to ooci, newest first. Versions follow [semantic versioning](https://semver.org); while
the version is 0.x, a minor release may change the API.

## Unreleased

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
- **Stores** behind features, as ostore has them: `https` to pull from, and `s3`, `gcs` and
  `azure` to publish to and pull from. A directory and memory are always there.
- **Errors** have codes, listed in `Design.md`.
