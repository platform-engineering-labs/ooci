# Design

The rules ooci follows, written so that another implementation can follow them too. The test
vectors in `testdata/vectors` hold the cases that every implementation must agree on.

What is here is what is built. What is decided and not built yet, and how each decision was
come to, is in [docs/Plan.md](docs/Plan.md).

## Names

An image is named as Orbital names things: `publisher/repo/image`, as `acme.com/tools/app`.

- **A name has exactly three parts,** with `/` between them, none of them empty.
- **The publisher is the name of a domain,** as it is written when it is normalised: labels
  with `.` between them, each of 1 to 63 lower case letters, digits and hyphens with no hyphen at
  either end, and 253 bytes at most in all. There is no dot at its end and no port.
- **Each part is also a part of the path of an OCI repository:** lower case letters and digits,
  with `.`, `_`, `__` or a run of `-` between them. So the name is one that any OCI client
  takes: a publisher is a domain, and a name in OCI may have dots in it, so the name is the
  name.
- **The whole is 255 bytes at most,** which is what OCI clients hold a name to. Some of them
  count the host of the registry in the same 255.
- **Nothing is normalised.** What is not written so is not a name: `Acme.com/tools/app` is
  `invalid-name`, and is not read as `acme.com/tools/app`.
- **The vectors** are in `testdata/vectors/names.json`: each case is a `text`, and `ok` or the
  code of the error.

## References

A reference asks for one version of an image.

- **A name with a tag:** `acme.com/tools/app:1.2.0`. A tag is a letter, a digit or `_`, and then
  up to 127 more of letters, digits, `_`, `.` and `-`, which is what OCI has for one.
- **A name with a digest:** `acme.com/tools/app@sha256:<hex>`.
- **A name alone means the tag `latest`,** and is written back with it:
  `acme.com/tools/app:latest`.
- **A tag and a digest together are not taken.** A name has no colon in it, so what is before
  the `@`, or before the first `:` where there is no `@`, is the name, and is held to what a name
  is.
- **A tag of the form `sha256-` and 64 lower case hexadecimal digits is reserved** for what
  refers to an image, such as a signature, which is what clients fall back to where the
  referrers path is not there. So is one with `.` and anything after the digits, as
  `sha256-<hex>.sig`, which is how other tools tag a signature and the like. It is refused as a
  tag an image is published under: `reserved-tag`. It is not listed among an image's tags.
  With anything else after the digits it is a tag as any other.
- **The vectors** are in `testdata/vectors/references.json`: each case is a `text`, and `ok` or
  the code of the error. One that is a reference has the `image` it is of, its `tag` or its
  `digest`, and what it is `written` back as.

## Digests

- **A digest is `sha256:` and 64 lower case hexadecimal digits:** the SHA-256 of some bytes.
  There is no other kind.
- **A digest of another algorithm is `unsupported-digest`,** where it is written as OCI writes
  one: `sha512:…`. Anything else is `invalid-digest`: digits in upper case, or more or fewer
  than 64 of them.
- **The vectors** are in `testdata/vectors/digests.json`. A case of the kind `parse` is a
  `text`, and `ok` or the code of the error. A case of the kind `of` is a `text` and the
  `digest` of its bytes as UTF-8.

## Manifests and indexes

An image for one platform is a manifest: it names a configuration and layers, each by a
descriptor. An image for several platforms is an index: it names a manifest for each. A
descriptor names some bytes by their media type, their digest and their size.

- **A manifest or an index is kept as the bytes it was read as, and is written as those bytes
  and no others.** Its digest is theirs. What is parsed out of one is for reading, and is never
  written back.
- **Four media types are taken:**

  | Media type | What it is |
  |---|---|
  | `application/vnd.oci.image.manifest.v1+json` | an OCI image manifest |
  | `application/vnd.oci.image.index.v1+json` | an OCI image index |
  | `application/vnd.docker.distribution.manifest.v2+json` | Docker's manifest: read, and written only as it was |
  | `application/vnd.docker.distribution.manifest.list.v2+json` | Docker's manifest list: read, and written only as it was |

- **Which of them a document is is said by its own `mediaType`, and by nothing else.** One
  that has none is `invalid-manifest`: it is not taken for anything. One that says another is
  `unsupported-media-type`.
  - What a store says the media type of an object is is not relied on. A directory keeps none,
    so there is nothing to ask there; over HTTPS it is one request more for each manifest; and
    what a header says is not in the bytes the digest is of, so whoever can write the header
    could say that a manifest is an index.
- **What a document must be:**
  - a JSON object, and so is everything in it that names something: a descriptor and a
    platform. What is written as an array is refused;
  - with no field written twice, among the fields that are read;
  - with a `schemaVersion` that is the number 2;
  - a manifest has a `config` and `layers`, which may be empty, and no `manifests`. An index
    has `manifests`, which may be empty, and neither `config` nor `layers`. So no bytes are
    both;
  - every descriptor has a `mediaType`, a `digest` that is a SHA-256 digest, and a `size` that
    is a whole number that is not negative.
  - Anything else is `invalid-manifest`.
- **What is not known is passed over:** a field that is not read is no error, and stays in the
  bytes.
- **A manifest or an index is 4 MiB at most** (4 194 304 bytes). A larger one is `too-large`,
  and is not taken into memory.
- **A manifest is what names it says it is.** Where an index names a manifest, the manifest's
  own `mediaType` is the one in the index's descriptor, and its size is the one there:
  otherwise it is `invalid-manifest` or `size-mismatch`.
- **Indexes may be inside indexes, 4 deep at most.** Deeper is `invalid-manifest`.

### Platforms

- **A platform is written `os/architecture` or `os/architecture/variant`:** `linux/arm64`,
  `linux/arm/v7`. Each part is letters, digits, `.`, `_` and `-`. Anything else is
  `invalid-platform`.
- **A platform that is asked for matches one an index has** where the operating system and the
  architecture are the same, and the variant is the same where the one that is asked for says
  a variant. One that says none matches any. Nothing is normalised: `arm64` with no variant in
  an index is not `arm64/v8`.

## The store

**The objects are laid out as the OCI distribution API's paths**, so that a store served over
HTTPS is a registry that any OCI client can pull from, with nothing running:

```
v2/                                                   answers 200
v2/<publisher>/<repo>/<image>/manifests/<tag>         a manifest or an index
v2/<publisher>/<repo>/<image>/manifests/sha256:<hex>
v2/<publisher>/<repo>/<image>/blobs/sha256:<hex>
v2/<publisher>/<repo>/<image>/tags/list
```

So `docker pull registry.example/acme.com/tools/app:1.2.0` reads the same objects that ooci
reads from `s3://bucket/…` or from `https://registry.example/…`.

- **A store is read and written through [ostore](https://github.com/platform-engineering-labs/ostore),**
  and is named by a URL as ostore names one. The URL is of what holds `v2/`.
- **The colon of a digest is kept in the key.**
- **Blobs are not shared between images,** since a blob's key has the image's name in it.
  Versions of one image share what they have in common, since they are under one name.
- **A tag is one object:** an index where there is more than one platform, which every current
  client takes. There is no choosing by `Accept`.
- **The vectors** are in `testdata/vectors/keys.json`: each case is the `key` of a `manifest`
  of an `image` by its `tag` or its `digest`, of a `blob` by its `digest`, of the list of its
  `tags`, or of the `ping`.

### What is said of each object

A manifest must be served with its media type: it is set on the object when it is written.

| Object | Media type | `Cache-Control` |
|---|---|---|
| `manifests/sha256:<hex>` | the document's own `mediaType` | `public, max-age=31536000, immutable` |
| `manifests/<tag>` | the document's own `mediaType` | `no-cache` |
| `blobs/sha256:<hex>` | `application/octet-stream` | `public, max-age=31536000, immutable` |
| `tags/list` | `application/json` | `no-cache` |
| `v2/` | `application/json` | `no-cache` |

What is named by a digest never changes. A tag, the list of tags and the object that answers
`/v2/` may.

### The object that answers `/v2/`

- **A client asks for `/v2/` before anything else, and it must answer 200.** An object at the
  key `v2/`, of `{}`, does that in a bucket behind what serves it, with no rule to rewrite it.
- **It is under the root of the store, as every other key is:** in `s3://bucket/some/path` it
  is the object `some/path/v2/`. Its key ends with `/`, which ostore takes as the key of an
  object that is named as a folder.
- **Publishing makes sure it is there.** Whether the store has it is asked, and if it has
  none it is written on the condition that there is still none: where another wrote it
  meanwhile it is there, which is all that was wanted. It is never written over.
- **It is seen to before the tag is written,** so that a store never has a tag and nothing
  to answer `/v2/`. It is seen to once for each registry that is opened, and not for each
  image that is published.
- **A directory cannot hold it:** its name is the directory's. The store answers `unsupported`
  when it is written, which is no error here: the image is published without it, and what
  serves the directory must answer `/v2/` with 200 itself.
- **Whether a store has it can be asked.** A directory never does. Over HTTPS, it is whether
  what serves the store answers `/v2/`.

### Publishing

An image is published from an OCI image layout, to a reference.

- **The order:** blobs first; then manifests and then indexes, each after everything it names,
  and each under its digest; then the object that answers `/v2/`, if there is none; then the
  tag; then the list of tags. **A reader never finds a tag whose parts are missing,** nor a
  manifest whose blobs are.
- **Everything an index names is published:** every platform. A layout that lacks a part of
  the image is `missing-content`, and nothing that names the part is written.
- **Every object is checked against its digest before it is sent,** and a blob against the
  size its manifest says. One that is not what is said of it is `digest-mismatch` or
  `size-mismatch`.
- **What the store has is not sent again:** a blob, or a manifest under its digest, that the
  store has with the right size is passed over. Its bytes are not read back. A tag that is
  already these bytes is not written again.
- **So what a store has under a digest is trusted by its size alone, and is not repaired.**
  An object of the right size and of other bytes, which a fault or another writer left there,
  stays as it is however often the image is published, and the manifest and the tag that
  name it are written all the same. Reading every object back to find one out would cost as
  much as sending it. **Whoever pulls is still safe:** nothing is taken that is not its
  digest, so such an object is `digest-mismatch` to ooci, and is refused by every other
  client as well. The image cannot be pulled until the object is deleted and the image
  published again. An object under a digest is written with a `Cache-Control` that lets it
  be kept for a year, so what serves the store may go on answering with the old one until
  it is told to forget it.
- **A reference by digest** publishes under the digest alone: no tag is written, and the list
  of tags is not touched. A digest that is not the image's is `digest-mismatch`.
- **A tag is written over** whatever it named before.

### The list of tags

`tags/list` is a file, written when an image is published.

- **It is the JSON the registry API gives,** with nothing more and no space in it:
  `{"name":"acme.com/tools/app","tags":["1.2.0","latest"]}`. The tags are in the order of
  their bytes, each once.
- **Read, it is held to less:** it is a JSON object, `tags` may be `null` or not there, and
  what else it has is passed over. What is not that is `invalid-tag-list`. More than 4 MiB
  is `too-large`.
- **Only tags are in it.** What is not written as a tag is, and what is reserved for what
  refers to an image, is left out when the list is read, and so is not there when it is
  written again.
- **An image with no list has no tags.**
- **Two publishers at once are held apart by conditional writes.** The list is read with its
  version. If it has the tag, nothing is written. Otherwise the tag is added, and the list is
  written on the condition that it is still the version that was read, or that there is still
  none. Where that does not hold, another wrote it meanwhile: it is read again, and the work
  is done over.
- **After 10 times in a row it is `conflict`.** The image and its tag are published by then,
  and the list lacks the tag: publishing again adds it, and sends nothing else.
- **A store that says no version** of the list is `unversioned`, and the list is not written:
  it cannot be changed without losing what another may have written.
- **The list is written after the tag,** so a tag that is listed is there. A publisher that
  stops between the two leaves a tag that is not listed.

### Pulling

An image is pulled into an OCI image layout, by a reference.

- **By a tag,** the object under the tag is read, and its digest is worked out from its bytes.
  **By a digest,** the object under the digest is read, and is checked against it:
  `digest-mismatch`. What is not there is `not-found`.
- **Everything the manifest or the index names is then read,** each by its digest: a
  manifest's configuration and layers from `blobs/`, an index's manifests from `manifests/`.
  A part the store lacks is `missing-content`.
- **Of an index, the platforms that are pulled may be chosen.** The index is kept whole, as
  the bytes it is, and only the manifests for those platforms are read, with what they name.
  An entry of the index that says no platform is not one of them. An index with no manifest
  for any of them is `no-matching-platform`. Where what the reference names is a manifest and
  not an index, the choice says nothing: the manifest is pulled.
- **Everything is checked as it is written:** against its digest, and against the size that
  what names it says. A blob is written to a file beside where it goes, and takes its name
  only when it is what was asked for. **A mismatch leaves nothing under the name:** what was
  pulled before it stays, since it was checked, and the image is given no name in the layout.
- **A blob that is sent with more bytes than it is said to be is cut off.** No byte past the
  size its manifest says is kept, and reading stops at the first of them: the rest is not
  read to its end. It is `size-mismatch`.
- **What the layout already has is not fetched again:** a blob of the right size, and a
  manifest that is its digest. The tag itself is read each time, since it may have changed.
- **The order:** first every manifest and index is read, from what the reference names
  down, and each that an index names is added to the layout as it is read; then the blobs are
  fetched; then what the reference names is added; and the name last. So a name in a layout
  leads to nothing that was not pulled, but for the manifests of platforms that were not
  asked for, which the index still names. A pull that stops part of the way may leave
  manifests whose blobs are not there, and no name that leads to them.

### How much a pull may fetch

A store, or an image in it, may say that an image is of any size. So a pull has limits, and
what a manifest says is counted against them before anything it names is fetched.

| Limit | What it counts | Where none is said |
|---|---|---|
| a blob | the bytes one blob is said to be, by the manifest that names it | 16 GiB |
| in all | the bytes that are fetched: the manifests and indexes that are read, and the blobs the layout does not have | 64 GiB |
| objects | the manifests, indexes and blobs of the pull, each once, whether the layout has them or not | 10 000 |

- **A pull that would be more than a limit is `too-large`, before the first blob is asked
  for.** What the reference names is read and counted. Then each manifest that an index names
  is counted, by the size the index says, before it is read, and what it names in turn is
  counted when it has been read. Only when every manifest has been read, and all of it is
  within the limits, are the blobs fetched.
- **What the layout already has** is not fetched, so its bytes are not counted. It is counted
  as an object. What the reference names is always read, and its bytes are counted.
- **Of an index, only the platforms that are asked for are counted.**
- **A blob that is said to be more than the limit for one** is refused whether the layout has
  it or not.
- **A caller may say other limits, or none.**
- **The name in the layout is the reference,** as it is written back: `acme.com/tools/app:1.2.0`,
  `acme.com/tools/app:latest`, or `acme.com/tools/app@sha256:<hex>`.
- **A read of a blob that stops part of the way** is taken up from where it stopped, 3 times
  at most for one blob, where what stopped it is the store's `io`. A blob does not change, and
  whatever comes is checked against the digest all the same.

## An image layout

An image on a filesystem is an OCI image layout, as the OCI image-layout specification has it:

```
oci-layout               {"imageLayoutVersion":"1.0.0"}
index.json               an index of the images in it
blobs/sha256/<hex>       each manifest, index, configuration and layer
```

- **A layout is made** in a directory that is not there or is empty, with an `index.json` that
  lists nothing. A directory that has something in it and no `oci-layout` is not made one:
  `invalid-layout`.
- **A layout is opened** where `oci-layout` says the version `1.0.0` and `index.json` is a JSON
  object with a `schemaVersion` of 2. Its `mediaType` is not asked for. Anything else is
  `invalid-layout`.
- **No symbolic link is followed.** `oci-layout`, `index.json`, `blobs`, `blobs/sha256` and
  each blob are a file or a directory themselves, or the layout is `invalid-layout`: a layout
  that somebody else made is not a way to write outside it, or to read a file that is no blob.
- **A blob is added under its digest only if it is its digest.** It is written to a file in
  `blobs/sha256` whose name begins `.ooci-`, synced, and renamed. Other bytes are
  `digest-mismatch`, and that file is removed.
- **A manifest or an index is added as the bytes it is,** once they are found to be one.
- **An image is given a name** by an entry of `index.json` with the annotation
  `org.opencontainers.image.ref.name`. An entry that had the name before is taken out. The
  other entries, and everything else in `index.json`, stay as they were. The layout must have
  what is named: `missing-content`.
  - A name is any text that is not empty. The grammar the specification gives for one is not
    held to, since a reference is written as a name and a tag may be what that grammar does
    not take, as `_x` is.
- **An image is found by its name** as the first entry that has it.
- **`index.json` is 4 MiB at most,** as a manifest is.
- **Nothing holds two writers of one layout apart.** A layout is one writer's at a time.

## Errors

Every error has a code, which does not change. What is written of an error is for a person,
and may.

| Code | Meaning |
|---|---|
| `invalid-name` | text is not the name of an image |
| `invalid-tag` | text is not a tag |
| `reserved-tag` | a tag of the form `sha256-<hex>`, which is kept for what refers to an image |
| `invalid-digest` | text is not a digest |
| `unsupported-digest` | text is a digest of an algorithm other than SHA-256 |
| `invalid-platform` | text does not name a platform |
| `invalid-ref-name` | text is not a name an image is given in a layout: it is empty |
| `invalid-manifest` | bytes are not a manifest or an index, or not the one that what names them says |
| `unsupported-media-type` | a document says it is of a media type that is not one of the four |
| `too-large` | a manifest, an index, an `index.json` or a list of tags is larger than is taken into memory, or a pull is of more bytes or objects than its limits allow |
| `digest-mismatch` | the bytes that were found are not the ones the digest names |
| `size-mismatch` | what was found is not the size that was said of it |
| `not-found` | what was asked for is not there: a tag or a digest in a store, a name or a digest in a layout |
| `missing-content` | a part of an image is not there: a blob or a manifest that a manifest or an index names |
| `no-matching-platform` | an index has no manifest for any platform that was asked for |
| `invalid-layout` | a directory is not an OCI image layout, or cannot be made one |
| `invalid-tag-list` | the list of an image's tags is not one |
| `conflict` | the list of tags was changed by another writer 10 times in a row; the tag is published, and not listed |
| `unversioned` | the store says no version of the list of tags, so it is not changed |
| `read-only` | a registry that was opened to be read was asked to publish |
| `io` | reading or writing a file failed; the message names it |

An error of the store's has the code ostore gave it: `invalid-store`, `invalid-key`,
`access-denied`, `no-credentials`, `unsupported` or `io`.

## Serving a store

A store is a registry to a client once something serves it over HTTPS. What serves it must do
four things, each of which was shown to matter with Docker, podman, containerd, skopeo and
crane:

- **Answer each object with the media type it was written with.** The media type of a manifest
  is the one thing everybody who has served images from a bucket had to get right.
- **Answer `/v2/` with 200.** Docker and containerd pull where it answers 404 or 403: podman
  and crane do not. `v2/` must be at the top of the host, so a registry is a host of its own,
  or the top of one, and not a path under another site. In a bucket, the object at the key
  `v2/` that publishing writes is what answers. A directory has no such object, and what
  serves one must answer `/v2/` with 200 itself.
- **Answer 404 for what is not there.** S3 answers 403 for a missing object to one who may not
  list the bucket, which a client does not take for missing: what serves the bucket must be
  allowed to list it.
- **Encode nothing on the way.** A manifest that is asked for with `Accept-Encoding: gzip`
  must come as it was written: compression is off for what serves the store.

There is no authentication beyond what the store, or what serves it, has. A client asks for a
tag with `HEAD` and reads `Docker-Content-Digest`; an object store does not send that header,
and the client then gets the manifest and takes its digest itself.
