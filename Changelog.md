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
- **Stores** behind features, as ostore has them: `https` to pull from, and `s3`, `gcs` and
  `azure` to publish to and pull from. A directory and memory are always there.
- **Errors** have codes, listed in `Design.md`.
