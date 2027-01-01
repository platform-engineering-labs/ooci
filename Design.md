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
- **A platform has a normal form,** which is the one containerd has, so that two ways of
  writing one platform are one:

  | As it is written | In its normal form |
  |---|---|
  | an `os` or an `architecture` with upper case letters | in lower case |
  | the `os` `macos` | `darwin` |
  | `aarch64` | `arm64` |
  | `arm64` of the variant `v8` or `8` | `arm64` with no variant |
  | `x86_64`, `x86-64` | `amd64` |
  | `amd64` of the variant `v1` | `amd64` with no variant |
  | `i386` | `386` |
  | `arm` with no variant, or of the variant `7` | `arm` of the variant `v7` |
  | `arm` of the variant `5`, `6` or `8` | `arm` of `v5`, `v6` or `v8` |
  | `armhf` | `arm` of the variant `v7` |
  | `armel` | `arm` of the variant `v6` |

  A variant is compared in lower case. Anything else is as it is written.
- **A platform that is read from text is given in its normal form,** and is written back so:
  `linux/aarch64` is `linux/arm64`, and `linux/arm` is `linux/arm/v7`.
- **Platforms are compared in their normal form:** when the platforms of an index are chosen
  for a pull, when a base image is held to the platform that is built, and when a platform
  that is added to a tag is put in place of the one it is.
- **A platform that is asked for matches one an index has** where the operating system and the
  architecture are the same, and the variant is the same where the one that is asked for has
  a variant, each in its normal form. One that has none matches any: `linux/arm64` is asked of
  `arm64` of `v9` as well, and `linux/arm`, which is `v7`, is not asked of `v6`.
- **Two platforms are the same** where the operating system, the architecture and the variant
  are the same, each in its normal form.
- **What is written into a new index, and into the configuration of an image that is built,
  is the normal form.** What is read is compared in its normal form, and is otherwise left as
  it was written: an entry of an index that another tool wrote stays as it is.
- **The vectors** are in `testdata/vectors/platforms.json`. A case of the kind `parse` is a
  `text`, and what it is `written` back as, or the code of the error. One of the kind
  `normal` is a `platform` and its `normal` form. One of the kind `matches` is the platform
  that is `wanted` and the one an index `has`, whether the one `matches` the other, and
  whether the two are the `same`.

## The store

**The objects are laid out as the OCI distribution API's paths**, so that a store served over
HTTPS is a registry that any OCI client can pull from, with nothing running:

```
v2/                                                   answers 200
v2/<publisher>/<repo>/<image>/manifests/<tag>         a manifest or an index
v2/<publisher>/<repo>/<image>/manifests/sha256:<hex>
v2/<publisher>/<repo>/<image>/blobs/sha256:<hex>
v2/<publisher>/<repo>/<image>/tags/list
v2/<publisher>/<repo>/<image>/referrers/sha256:<hex>  what refers to a manifest or an index
v2/<publisher>/<repo>/<image>/manifests/sha256-<hex>  the same, under a tag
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
  `tags`, of the `ping`, of the list of what refers to a `digest` as `referrers`, and of that
  list under a tag as `referrers-tag`.

### What is said of each object

A manifest must be served with its media type: it is set on the object when it is written.

| Object | Media type | `Cache-Control` |
|---|---|---|
| `manifests/sha256:<hex>` | the document's own `mediaType` | `public, max-age=31536000, immutable` |
| `manifests/<tag>` | the document's own `mediaType` | `no-cache` |
| `blobs/sha256:<hex>` | `application/octet-stream` | `public, max-age=31536000, immutable` |
| `tags/list` | `application/json` | `no-cache` |
| `referrers/sha256:<hex>` | `application/vnd.oci.image.index.v1+json` | `no-cache` |
| `manifests/sha256-<hex>` | `application/vnd.oci.image.index.v1+json` | `no-cache` |
| `v2/` | `application/json` | `no-cache` |

What is named by a digest never changes. A tag, the list of tags, the list of what refers to
an image and the object that answers `/v2/` may.

- **A manifest is written with its digest beside it.** Every manifest and index, under a tag
  and under its digest, and every list of what refers to an image, under `referrers/` and
  under its tag, is written with the metadata `dockercontentdigest`, whose value is the
  digest of the object's own bytes: `sha256:<hex>`. A blob, the list of tags and the object
  that answers `/v2/` have none.
  - A registry answers a manifest with the header `Docker-Content-Digest`. An object store
    cannot send that header, but it sends back an object's own metadata as a header of its
    own, and what serves the store can make the one of the other: see
    [Serving a store](#serving-a-store).
  - The metadata is what ostore keeps for an object: a bucket keeps it, a directory keeps
    none.
- **A tag that does not say the digest of its bytes is written again,** though it is the same
  bytes: so publishing an image again puts right a tag that was written before the digest
  was said. The same holds for a list of what refers to an image, and for its tag, when
  something is added to it or an image is published with what refers to it. In a directory,
  which keeps no metadata, a tag is therefore written each time.
- **A manifest under its digest that the store has, of the right size, is not sent again,**
  whether it says its digest or not, as below. One that was written before the digest was
  said is put right by deleting it and publishing again, or by a tool of the store's own.
- **A blob that is copied from another image** is copied as it is, with what it had: no
  digest is said of a blob.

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
  already these bytes, and says their digest beside it, is not written again.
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
- **A tag is written over** whatever it named before: the last writer wins. Adding a platform
  to a tag, below, is the one write of a tag that is not so.

### Adding a platform to a tag

Where each platform is built by a runner of its own, none of them has the others, and no one
of them can publish the index. Each adds its platform to the tag.

- **The image is published under its digest,** its blobs first and then its manifest, as any
  image is. It is an image for one platform: an index is not added.
- **The tag is then read with its version, and written back as an index** that has what it
  had and this image, on the condition that it is still that version, or that there is still
  none. Where that does not hold, another runner wrote it meanwhile: it is read again, and the
  work is done over. So two runners at once do not each undo the other.
  - A tag that is not there becomes an index of this image alone.
  - A tag that is an index has this image added to its entries, or put in place of the
    entry of the same platform: the same `os`, `architecture` and `variant`, each in its normal
    form, so that an image for `arm64` takes the place of an entry that says `arm64` of
    `v8`. The other
    entries stay as they were, with whatever they have, and so does whatever else the index
    has. The manifests they name are not read: a platform that the store has and the runner
    does not is left alone, and stays listed.
  - A tag that is one image becomes an index of that image and this one. Which platform that
    image is for is what its configuration says, which is read from the store. Where both are
    for one platform, the index has this one alone.
- **The same platforms are the same index, whichever runner was first.** The entries are in
  the order of their platforms: by `os`, then `architecture`, then `variant`, then
  `os.version`, each as bytes, with what has none before what has one, and an entry that
  says no platform after the others. The index is written as JSON with no space, and the names
  of every object in the order of their bytes. So the digest that is signed when the last
  platform is in does not depend on which runner finished first.
- **The index is written under its digest first,** and then under the tag, as an OCI image
  index whatever it was before. An index that was written and lost to another writer stays in
  the store under its digest, and nothing names it.
- **The tag is then added to the list of tags.**
- **After 10 times in a row it is `conflict`.** The image is in the store under its digest,
  and the tag does not have it: adding it again sends nothing but the tag.
- **This is the one write of a tag that is on a condition.** A plain publish writes a tag
  whatever is there, and the last writer wins: it is for whoever has the whole of what the tag
  is to be. A publish that comes between a runner's reading of the tag and its writing makes
  the runner read again, and add its platform to what was published. A publish that comes
  after takes the place of the index, with every platform in it.
- **A signature of what the tag named is not a signature of what it names now.** Each
  platform that is added makes a new index, with a digest of its own, and a signature is of a
  digest. So an index that is built this way is signed once, when the last platform is in:
  until then the tag is not signed, and verifying it says so.

### Copying blobs in the store

Blobs are not shared between images, since a blob's key has the image's name in it. What is
done about it is done when an image is published:

- **Whoever publishes names other images of the store to look in.** A blob that the image
  lacks there, and that one of those has under its own name with the same size, is copied by
  the store to the image's key, and is not sent. The others are looked in in the order they
  are named, and the first that has the blob is the one it is copied from.
- **A copy is trusted as a blob the image already has is:** by its size alone. It is not read
  back. Whoever pulls checks every blob against its digest, as ever.
- **The copy has what the blob had:** its media type and its `Cache-Control`.
- **Nothing that is stored is different for it.** An image whose blobs were copied is the
  objects it would be if they had been sent.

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

### What refers to an image

A signature, and whatever else is about an image and is not a part of it, is a manifest of its
own with a `subject` that names the image's manifest or index. It is kept under the image's
name, by its digest, as anything else is. What the registry API answers for
`referrers/<digest>` is a file here:

- **`referrers/sha256:<hex>` is an OCI image index** of what refers to the manifest or the
  index with that digest. Each entry names a manifest, with its `artifactType` and its
  annotations: the `artifactType` is the manifest's own, or the media type of its
  configuration where it has none.
- **The same bytes are under the tag `sha256-<hex>`,** which is what clients fall back to
  where the referrers path is not there. Both are written, with the media type of an index
  and `no-cache`.
- **Read, the list is the first that is there:** `referrers/sha256:<hex>`, and then the tag.
  With neither, nothing refers to the image. What is not an index is `invalid-manifest`.
- **What is listed is not trusted for being listed.** Whoever reads a manifest that is listed
  checks it against the digest and the size the entry says, and checks that its `subject` is
  the image.
- **Two writers at once are held apart by conditional writes,** as for the list of tags. The
  list is read with its version; an entry is added unless one with its digest is there; and
  the list is written on the condition that it is still the version that was read, or that
  there is still none. Where there is no list and the tag is there, what the tag has is what
  the list begins with. After 10 times in a row it is `conflict`: what was written is in the
  store, and is not listed.
- **The tag is then given what the list has,** and the list is looked at again: if it was
  written meanwhile, the tag is given what it has now. So whichever writer is last leaves the
  two the same.
- **Written, the list is compact JSON,** with an entry for each manifest in the order they
  were added. Entries that another tool wrote are kept as they were.
- **Publishing an image does not touch the list,** unless it is asked to publish what refers
  to the image as well.

### Moving what refers to an image

- **A pull may take what refers to the image with it.** Each manifest in the list for what the
  reference names is read, checked against its digest and its size, and must have that image
  as its `subject`: one that does not is `invalid-manifest`. Its blobs are pulled as an
  image's are, and all of it counts against the limits of the pull. What refers to a manifest
  inside an index, and what refers to what refers, is not followed.
- **In a layout, what refers to an image is listed in `index.json`,** as an entry with no
  name. An image layout has no list of what refers to what, so it is found again by reading
  each manifest that `index.json` lists and keeping those whose `subject` is the image.
- **A publish may send what refers to the image in the layout.** Each is sent as the image
  is, under its digest, and is then added to the list, before the tag is written.
- **A pull may be held to a digest.** Where the reference is a tag and names something else
  by now, it is `digest-mismatch` and nothing is pulled. This is how an image that was
  verified is pulled by its tag.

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

## Layers

A layer is made from entries: a path inside the image, and what is there. **A layer is the same
bytes for the same entries,** whoever makes it and when. Nothing is read from a filesystem's
metadata: what the caller says of an entry is what the layer says. Nothing of the machine gets
in: no umask, no locale, no name of a user, and no time but the ones that are given.

### Entries

- **An entry is** a directory; a regular file, with its size and its contents; a symbolic link,
  with its target; a hard link, to another path of the same layer; a whiteout, which hides a
  path from layers below; or an opaque directory, which hides everything layers below have in
  that directory. Devices, sockets and pipes are not made.
- **Each has a mode:** the nine permission bits, with setuid, setgid and sticky. More than
  those twelve bits is `invalid-entry`. A symbolic link's is `0777`. A hard link has none of
  its own: it is the file it links to, and is written with that file's mode, owner and time. A
  whiteout or opaque marker is written as an empty regular file with mode `0000` and owner `0:0`.
- **Each has an owner,** a user and a group as numbers, which are 0 and 0 where none is said.
  No name of a user or a group is written.
- **Each has a time,** in whole seconds after the Unix epoch: its own, or the layer's where it
  has none. The layer's is the epoch where none is said.
- **A path** is from the root of the image, as UTF-8, with `/` between its parts and none
  before the first or after the last: `usr/bin/app`. One that is empty, begins or ends with
  `/`, has a NUL, or has a part that is empty, `.` or `..` is `invalid-entry`. So is one with
  a part that begins `.wh.`: whiteouts are made only through `Entry::whiteout` (written as
  `.wh.<name>`) and `Entry::opaque` (written as `<dir>/.wh..wh..opq`, or `.wh..wh..opq` at
  the root, where `dir` may be empty).
- **A path is given once.** Twice is `duplicate-entry`.
- **What is in something is in a directory.** An entry whose parent is given, and is a file or
  a link, is `not-a-directory`.
- **A directory that no entry names, and that an entry is in, is written** as a directory of
  mode `0755`, owned by 0 and 0, with the layer's time.
- **A hard link is to a regular file of the layer that is before it** in the order below. To
  a path that is not in the layer, to what is not a regular file, to another hard link, or to
  a file that is after it, it is `invalid-hard-link`.
- **A symbolic link's target is the caller's,** and is not checked, but that it is not empty.
- **A file's contents are as many bytes as it was said to be.** More or fewer is
  `size-mismatch`. A file is read as it is written, and is not held in memory.

### The tar

A layer is a tar in the pax format of POSIX.1-2001, written in one way. **Its SHA-256 is the
layer's `diff_id`,** which is what an image's configuration names a layer by, and is what
another implementation must have for the same entries.

- **The order** is that of the paths as bytes, whatever order the entries are given in. A
  path is compared as it is given, with no `/` at its end. So a directory is before what is in
  it, and `a-b` is between `a` and `a/b`.
- **Everything is in blocks of 512 bytes.** An entry is a header block, and, for a file, its
  contents, followed by zero bytes up to a whole block. After the last entry are two blocks of
  zero bytes, and nothing after them.
- **The header block,** in which every byte that is not said here is zero:

  | Offset | Length | Field | What is written |
  |---|---|---|---|
  | 0 | 100 | name | the first 100 bytes of the path; a directory's path has a `/` at its end |
  | 100 | 8 | mode | seven octal digits, with zeros before them, and a NUL |
  | 108 | 8 | uid | the same |
  | 116 | 8 | gid | the same |
  | 124 | 12 | size | eleven octal digits, with zeros before them, and a NUL: the bytes of a file's contents, and 0 for anything else |
  | 136 | 12 | mtime | the same: the seconds after the epoch |
  | 148 | 8 | chksum | six octal digits, with zeros before them, a NUL and a space: the sum of the bytes of the block, with these eight taken as spaces |
  | 156 | 1 | typeflag | `0` a file, `5` a directory, `2` a symbolic link, `1` a hard link |
  | 157 | 100 | linkname | the first 100 bytes of the target of a link |
  | 257 | 6 | magic | `ustar` and a NUL |
  | 263 | 2 | version | `00` |

  `uname`, `gname`, `devmajor`, `devminor` and `prefix` are zero bytes. The `prefix` is never
  used: a path that does not go in `name` is in an extended header.
- **An extended header is before the header of an entry** where something of the entry does
  not go in its fields. It has one record for each of these, and no other:

  | Record | Where |
  |---|---|
  | `gid` | the group is more than 2097151, which is seven octal digits; the field is then 0 |
  | `linkpath` | the target of a link is more than 100 bytes, or has a byte that is not ASCII |
  | `mtime` | the time is more than 8589934591, which is eleven octal digits; the field is then 0 |
  | `path` | the path, with its `/` where it is a directory's, is more than 100 bytes, or has a byte that is not ASCII |
  | `size` | a file is more than 8589934591 bytes; the field is then 0 |
  | `uid` | the user is more than 2097151; the field is then 0 |

  - The records are in that order, which is the order of their names.
  - A record is its own length in decimal, a space, the name, `=`, the value and a newline.
    The length is that of the whole record, itself included. Numbers are decimal.
  - The extended header is a header block with the name `PaxHeader`, the mode `0000644`, the
    user 0 and the group 0, the size of its records, the time 0 and the typeflag `x`; then
    the records, and zero bytes up to a whole block.
- **Not written:** global extended headers, GNU's headers, sparse files, and anything after
  the two blocks of zeros.
- **The vectors** are in `testdata/vectors/layers.json`: each case is the `entries` of a
  layer in the order they are given in, the layer's `mtime`, and the `diff_id` and the size
  of the tar, or the code of the error. An entry has a `path`, a `kind` of `directory`,
  `file`, `symlink`, `hard-link`, `whiteout` or `opaque`, and where it has them a `mode`, a
  `uid`, a `gid`, an `mtime`, a `target`, and the contents of a file as `contents_b64`, with
  the `size` it is said to be where that is another.

### Compression

- **A layer is the tar as it is,** of the media type
  `application/vnd.oci.image.layer.v1.tar`, **the tar compressed with gzip,**
  `application/vnd.oci.image.layer.v1.tar+gzip`, which is what is made where nothing is said,
  **or the tar compressed with zstd,** `application/vnd.oci.image.layer.v1.tar+zstd`.
- **The gzip is one member,** whose header has no name, no comment, the time 0 and the
  operating system 255, which is "unknown". It is compressed at level 6.
- **The zstd is one frame,** compressed at level 3.
- **The compressed bytes are not held to be the same in another implementation,** or in
  another version of the compressor: only that this one, as it is, makes the same bytes for
  the same tar. What every implementation agrees on is the `diff_id`. So the digest of a
  layer's blob, and with it the digest of the manifest, is the same for two builds by one
  version of this library, and need not be between this library and another.
- **A layer is written to the layout as it is made,** with the digest of the blob and the
  `diff_id` worked out on the way. It takes its name when all of it is there.

### Entries from a directory

For a caller that has a directory on disk, entries are made from it: its directories, its
files and its symbolic links, with paths from it.

- **From the disk come** the names, the contents, the targets of links, and the permission
  bits with setuid, setgid and sticky, which is where a disk says that a file is run.
- **Not from the disk:** who owns a file, which is the user and the group the caller gives
  for all of them; when it was changed, which is the layer's time; and whether two names are
  one file, which they are not in the layer.
- **A name that is not UTF-8, and what is neither a directory, a file nor a link,** is
  `invalid-entry`.

### Reading a file out of an image

A file is read out of the layers of an image that is in a layout: for one thing, to learn
which number a name is from a base image's `/etc/passwd`.

- **The layers are read from the top one down,** and the first that says anything of the
  path is the one that is believed:
  - the file itself. Where a layer has the path more than once, it is the last;
  - a whiteout of it, or of a directory it is in: a name in that directory that is `.wh.` and
    the name that is taken away. Or `.wh..wh..opq` in a directory it is in, which takes away
    everything the layers below have there. The file is then not there;
  - something that is not a directory at the path of a directory it is in. The file is then
    not there.
- **In one layer, the file is believed before the whiteout:** a whiteout is of what is
  below.
- **What is at the path and is a directory or a link is `not-a-file`.** Links are not
  followed.
- **A layer is checked against its digest before it is read.** It is a tar, or one compressed
  with gzip or zstd, of OCI's media types or Docker's. Another is `unsupported-layer`, and
  what is not a tar is `invalid-layer`. It is read as ustar, pax, or with GNU's long names.
- **No more than 64 GiB of a layer is read,** once it is not compressed, and no more of the
  file than the caller says: `too-large`. A few bytes of gzip or zstd can be very many.

### Resolving paths in an image

A base image may have directories that are symbolic links (`bin -> usr/bin`, `lib -> usr/lib`).
A layer written on top of it that creates `lib/libfoo.so` would replace the link `lib` with a
directory when unpacked. `Paths::of_image` reads the symbolic links of an image's layers once
(bottom to top, applying whiteouts, opaque directories and replacements) so a caller can
resolve paths before building entries:

- **`resolve_parent`** follows symbolic links along every parent directory of a path and leaves
  the final name untouched (for regular files and symlinks).
- **`resolve`** follows symbolic links along every component including the final name (for
  directories; returns `""` if the path resolves to the root of the image).
- `..` at the root stays at the root, as POSIX does.
- Following more than 40 symbolic links (`SYMLINK_MAX`) fails with `symlink-loop`.

## Owners that are names

A layer has numbers and no names. Where a caller has an owner as a name, which number it is
is what the image itself says:

- **`root` is 0,** as a user and as a group, whatever the image says and whether it says
  anything.
- **Any other user is the number that the image's `/etc/passwd` gives it,** and any other
  group the number that its `/etc/group` gives it: the third field of the first line whose
  first field is the name.
- **Where the image has no such file, the name is no number:** `no-passwd`, `no-group`.
  Where the name is not in the file: `unknown-user`, `unknown-group`. An image that needs the
  number is then not built.
- **The files are read as they are written:** lines of fields with `:` between them. A line
  that is empty, or begins with `#`, `+` or `-`, is passed over. A line with no name, fewer
  than three fields, or a third field that is not a number from 0 to 4294967295 is
  `invalid-passwd` or `invalid-group`, and so is a file that is not UTF-8.
- **The files are the image's own:** those among the entries it is built from, or those of
  its base image, read out of its layers as above, 4 MiB of each at most.

## Building an image

An image for one platform is built from layers that are in a layout: a configuration and a
manifest are written there. **An image is the same bytes for the same layers, the same
configuration and the same times,** and so has the same digest.

- **The platform** is an `os` and an `architecture`, and a `variant` where there is one.
- **The layers** are in the order they are given, the lowest first. Each is a blob the layout
  has, with its `diff_id`: one that was made as above, or one whose `diff_id` is worked out
  by reading it. A layer the layout lacks is `missing-content`.
- **The configuration** is an OCI image configuration, written as JSON with no space and the
  names of every object in the order of their bytes:
  - `os`, `architecture`, `variant` where there is one;
  - `created`: the time the caller gives, as RFC 3339 in UTC to the second. It is the Unix
    epoch, `1970-01-01T00:00:00Z`, where none is given;
  - `config`, where anything of it is said: `User`, `ExposedPorts`, `Env`, `Entrypoint`,
    `Cmd`, `Volumes`, `WorkingDir`, `Labels` and `StopSignal`, each only where it is said.
    A port and a volume are a name with an empty object;
  - `rootfs`: `{"type":"layers","diff_ids":[…]}`, a `diff_id` for each layer in order;
  - `history`: an entry for each layer, and for each step that made none, in the order they
    are given, with `created` as above, `created_by`, `comment` and `author` where they are
    said, and `empty_layer` true for a step that made no layer.
- **The manifest** is an OCI image manifest: `schemaVersion`, `mediaType`, `config` and
  `layers`, in that order, with no space. The configuration's media type is
  `application/vnd.oci.image.config.v1+json`.
- **These bytes are this implementation's.** Another may write the same configuration with
  other bytes, and so have another digest for the same image: what the two must agree on is
  each layer's `diff_id`.

### On a base image

- **The base is an image in the same layout,** by the digest of its manifest. An index is
  taken for its manifest of the platform that is built: `no-matching-platform` where it has
  none.
- **A base for another platform is refused:** `wrong-platform`. The base's configuration
  says which it is for, and it is the one that is built where the `os` and the `architecture`
  are the same, and the `variant` is the same where the one that is built says a variant.
- **The layers are the base's, as its manifest names them, and then the new ones.** The
  `diff_ids` likewise. A base whose configuration does not have a `diff_id` for each of its
  layers is `invalid-config`.
- **The history is the base's, as it is, and then the new.**
- **The configuration begins as the base's,** with everything it has, and then:
  - `os`, `architecture` and `created` are the new image's, and `variant` where one is said;
  - `User`, `WorkingDir`, `StopSignal`, `Entrypoint` and `Cmd` are each the new one where one
    is said, and the base's otherwise. An `Entrypoint` that is said with no `Cmd` takes the
    base's `Cmd` away, which was for the base's entrypoint;
  - `Env` is the base's, with each variable that is said in place of the one of its name, or
    after the others;
  - `Labels`, `ExposedPorts` and `Volumes` are the base's and the new ones, and a label that
    is said is in place of the one of its name.

### An index of several platforms

Where one machine builds every platform, it makes the index itself and publishes it once.

- **An index lists manifests that are in the layout,** each with its `mediaType`, its
  `digest`, its `size` and its `platform`: the one its descriptor says, or the one its
  configuration says where its descriptor says none, in its normal form.
- **Two of one platform are `duplicate-platform`,** and an index in an index is
  `invalid-manifest`.
- **An index is written in one way, however it is made.** Its entries are in the order of
  their platforms, whatever order they are given in: by `os`, then `architecture`, then
  `variant`, then `os.version`, each as bytes, with what has none before what has one. It is
  JSON with no space, and the names of every object in the order of their bytes.
- **So an index that one machine makes, and the index a tag becomes when the same manifests
  are added to it one at a time,** in whatever order, are the same bytes, with one digest:
  one signature is of both.
- **An index in another order** is not made here. One that a caller has as bytes is added to
  a layout as the bytes it is, as any manifest is.

## A layout as a tar

A layout is written as one file for what loads images: `docker load`, `podman load` and Apple's
`container image load`.

- **The tar is the layout:** `oci-layout`, `index.json` and `blobs/sha256/<hex>`. It is
  written as a layer is, in the tar set out above, with every file of mode `0644` and every
  directory `0755`, owned by 0 and 0, at the Unix epoch. So the same layout is the same tar.
- **Of one image,** it has the blobs that image leads to and no others, each checked against
  its digest as it is written, and an `index.json` that lists the image alone. Where it was
  asked for by a name, its entry has that name as `org.opencontainers.image.ref.name`, and as
  `io.containerd.image.name` with `:latest` after it where the name has no tag, which is the
  name it is loaded as. What refers to the image is left out.
- **Of everything,** it has every blob of the layout and its `index.json` as it is.
- **There is also a `manifest.json`,** which is the list Docker's own loader reads: for each
  image for one platform, `Config` and `Layers` as paths of the tar, and `RepoTags` with its
  name.
- **An index has no entry there, unless a platform is said for that loader.** It is then
  listed as its manifest of that platform, which matches as a platform that is asked for
  does: `no-matching-platform` where the index has none. The tar is the whole index all the
  same, with every platform's blobs, and `manifest.json` is one file more in it.
- **Which loader takes which, as it was shown:**

  | Loader | What it takes |
  |---|---|
  | Apple's `container image load` | the layout, with one image or an index |
  | `podman load` | the layout, with one image or an index |
  | `docker load`, with Docker's classic image store, which holds one platform | `manifest.json`: one image for one platform. A tar with none is refused: "does not contain a manifest.json" |

  The tar of an index with a platform said for Docker's loader is loaded by it, and what it
  loads runs: the same tar is loaded by Apple's `container` too, which takes the index.
- **Read back,** every file of the tar named `blobs/sha256/<hex>` is added to a layout,
  checked against the digest its name says. Then each entry of the tar's `index.json` is
  listed in the layout: one with a name is given that name there. Nothing else of the tar is
  read, and no path of the tar is a path that is written to. A tar with no `oci-layout` of
  version 1.0.0, or no `index.json`, is `invalid-layout`.

## Signatures

**A signature is a Notary Project signature**, which is the CNCF's: an X.509 chain signs a
payload that names the image's digest, and it is stored as what refers to the image. The stock
`notation` verifies what is signed here, and what `notation` signs is verified here.

### The envelope

The envelope is a JWS in the flattened JSON serialization, as the Notary Project's JWS
envelope specification has it, with one signature.

- **The envelope is a JSON object of `payload`, `protected`, `header` and `signature`,** and
  nothing else. `payload`, `protected` and `signature` are base64url with no padding.
- **The payload** is of the media type `application/vnd.cncf.notary.payload.v1+json`:
  `{"targetArtifact":{"digest":…,"mediaType":…,"size":…}}`, which names the manifest or the
  index that is signed.
- **The protected header** has:

  | Header | Value |
  |---|---|
  | `alg` | `ES256` |
  | `cty` | `application/vnd.cncf.notary.payload.v1+json` |
  | `io.cncf.notary.signingScheme` | `notary.x509` |
  | `io.cncf.notary.signingTime` | when the signer says it signed: RFC 3339, in UTC, to the second |
  | `io.cncf.notary.expiry` | when what is signed is no longer to be used, if the signer says so |
  | `crit` | `io.cncf.notary.signingScheme`, and `io.cncf.notary.expiry` where there is one |

- **The header that is not signed** has `x5c`: the signer's certificate, its issuer's and the
  root's, in that order, each as base64 of its DER. And `io.cncf.notary.signingAgent`, which
  is `ooci/<version>`.
- **The signature** is ECDSA on P-256 with SHA-256 over the ASCII of `protected`, `.` and
  `payload` as they are in the envelope. It is the 64 bytes `r || s`.
- **Only ES256 is made.** The standard has ECDSA and RSASSA-PSS, and neither Ed25519 nor RSA
  PKCS #1 v1.5, so an image is signed with an opki signer whose key is ECDSA P-256. Its
  issuer and its root may be of any algorithm opki has. A signer of another algorithm is
  `unsupported-key`.

### The manifest of a signature

- **An OCI image manifest** with `artifactType` `application/vnd.cncf.notary.signature`; the
  empty configuration, `application/vnd.oci.empty.v1+json`, which is the two bytes `{}`;
  exactly one layer, of `application/jose+json`, which is the envelope; a `subject` that
  names the manifest or the index that is signed; and two annotations:
  `io.cncf.notary.x509chain.thumbprint#S256`, a JSON array, as a string, of the SHA-256 of
  each certificate of `x5c` in lower case hexadecimal digits, and
  `org.opencontainers.image.created`, the time of signing.
- **Read, it may also be as it was written before there was an `artifactType`:** with none,
  and a configuration whose media type is `application/vnd.cncf.notary.signature`. That is
  how `notation` 1.3 writes one for a registry that has no referrers API.
- **The annotations are not read.** They are not signed, and nothing is decided by them.

### Signing

- **What is signed is a digest.** The reference is read once, and the signature is of the
  manifest or the index it names then.
- **Who may sign an image is its publisher.** The signer's certificates are of the domain
  that is the first part of the image's name, or it is `wrong-publisher`. The key is the
  signer certificate's, the chain is the signer, its issuer and its root, each issued by the
  next, or it is `invalid-signer`. So is a chain with a certificate that is not valid at the
  time of signing.
- **Nothing is written where a signer is refused.**
- **The order:** the envelope and the empty configuration as blobs, the manifest under its
  digest, and then the entry in the list of what refers to the image. A reader never finds a
  signature listed whose parts are missing.
- **Signing again adds another signature,** as `notation` does. Two envelopes by one key are
  not the same bytes.
- **There is no timestamp of a timestamping authority.**

### Whose signature it must be

**Who may sign an image is its publisher.** The image `acme.com/tools/app` is verified against
the trust of `acme.com` as opki has it: the roots the domain publishes in DNS, and the
certificates it publishes under them. No trust policy is written by hand, and no directory of
trusted certificates is read: the name says whose signature is wanted.

- **The certificates in the envelope are not what is trusted.** `x5c` is not signed, and
  whoever can write the store can write it. Its first certificate is used for one thing: to
  say which key signed. The key's id is opki's, the SHA-256 of its `SubjectPublicKeyInfo`.
- **The signer's chain is looked up by that key id in the publisher's trust,** as opki looks
  one up for a signature of its own: the certificate the publisher has for that key, the
  issuer that certificate names, and the root the issuer names, which the publisher lists.
  The signature is then checked under the key of the certificate that was found. A
  certificate that the publisher no longer publishes does not exist, which is how a signer is
  withdrawn.
  - The certificate that was found and the one in the envelope are for the same key, since
    that is how it was found. They need not be the same bytes: opki names a signer by its
    key, and a certificate that was renewed for the same key is that signer's.
- **The trust is one of three:**
  - *A snapshot* of the publisher's trust, as opki keeps one. Nothing is fetched.
  - *A lookup:* the chain is resolved in DNS for each signature, with DNSSEC, by opki.
  - *The roots alone:* the roots are a snapshot's, and the signer's and the issuer's
    certificates are taken from `x5c` where the snapshot does not have them. This is what a
    tool that knows nothing of opki does, and it is weaker: a signer that was withdrawn is
    not found out. So every certificate of the chain must also be valid at the time of
    verifying, as `notation` asks: `certificate-expired`. A root is never taken from `x5c`.
- **The chain is held to opki's rules, by opki:** each certificate is of opki's profile for
  its role, a signer under an issuer under a root; each names the publisher's domain; the
  root is one the publisher lists; each signature of the chain verifies; and each was valid
  at the time the signer says it signed, which is not after the verifier's clock by more than
  five minutes. A certificate that runs out later does not undo what was signed while it was
  valid.

### Verifying

What is verified is a digest. The reference is read once, and the manifest or the index it
names then is what the signatures are held to. **What is pulled afterwards is that digest,**
and not the tag, which may name another by then.

1. **What refers to the image is listed,** and the entries whose `artifactType` is
   `application/vnd.cncf.notary.signature` are the signatures. With none, the image is
   `not-signed`. The first 50 are looked at.

For each signature, in this order, and the first that does not hold is why it is refused:

2. **Its manifest** is read and checked against its digest and its size. It is an OCI image
   manifest that is a signature's, as above, with one layer: `invalid-manifest`. Its
   `subject` is the image, by digest, size and media type: `wrong-target`. Its layer is
   `application/jose+json`: `application/cose` is `unsupported-signature`. The layer is 1 MiB
   at most: `too-large`.
3. **The envelope** is read and checked against its digest and its size, and is read as an
   envelope:
   - `invalid-envelope` for what is not one: JSON that is not an object of the four parts and
     nothing else; a name that is written twice, at any depth; base64url that is padded, or
     that is not written the one way there is; no `alg`, `cty`, `crit`, signing scheme or
     signing time; an `alg` that no signature may have, as `none`, `HS256`, `RS256` and
     `EdDSA` are; a `crit` that is empty, names a header twice, names `alg`, `cty` or `crit`,
     names a header that is not there, or does not name the signing scheme; an expiry that
     `crit` does not name; a time that is not RFC 3339; no `x5c`, or one that is empty or is
     not base64; a signature that is not 64 bytes.
   - `unsupported-signature` for one that is an envelope, of a kind that is not verified
     here: an `alg` of `PS256`, `PS384`, `PS512`, `ES384` or `ES512`; the scheme
     `notary.x509.signingAuthority`; a `cty` of another payload; a header in `crit` that is
     not known, as a plugin's is; or a timestamp of a timestamping authority,
     `io.cncf.notary.timestampSignature`. Nothing says it is not a good signature.
   - A protected header that is not in `crit` and is not known is passed over, and so is
     whatever else the header that is not signed has.
4. **The first certificate of `x5c`** is an opki certificate, or the error is opki's:
   `certificate`, `profile`. It is of the publisher's domain: `wrong-publisher`.
5. **The chain** of that certificate's key is found in the publisher's trust and checked, as
   above. The error is opki's: `trust-domain-mismatch`, `certificate-not-found`, `wrong-role`,
   `root-not-listed`, `publisher-mismatch`, `chain`, `signed-in-future`,
   `not-valid-at-signing`, `trust-expired`. With the roots alone, `certificate-expired`.
6. **The algorithm:** the key of the signer that was found is ECDSA P-256, which is what
   `ES256` says: `algorithm-mismatch`.
7. **The signature** verifies over `protected`, `.` and `payload` under that key:
   `bad-signature`.
8. **The payload** is read, now that it is known who signed it. It is a JSON object with a
   `targetArtifact` that has a `mediaType`, a SHA-256 `digest` and a `size`:
   `invalid-envelope`. They are the image's: `wrong-target`. So a signature that is moved
   from one image to another, or that stays under a tag that has moved, is not a signature of
   what it is beside.
9. **The expiry,** where the signer gave one, is after the verifier's clock:
   `signature-expired`.

- **One signature that holds is enough.** The image is then its publisher's, and what was
  verified is given with who signed it: the publisher, the name and the key id of the signer's
  certificate, when it says it signed, and the digest of the signature. The signatures that
  did not hold are given with it, each with why.
- **With none that holds,** each signature is given with why. The code is that reason's where
  every signature has the same one, and `no-valid-signature` where they differ.
- **A layout is verified as a store is,** with what `index.json` lists as referring to the
  image. The name of the image is given by whoever asks, since a layout does not say whose
  an image is.
- **The vectors** are in `testdata/vectors/envelopes.json`: each case is an `envelope_b64`,
  the `image` it is to be a signature of and its `image_name`, a `trust` as opki writes a
  snapshot, whether that is a `snapshot` or `roots`, the verifier's clock `now`, and `ok` or
  the code. They are steps 3 to 9. The keys they were signed with are kept nowhere.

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
| `conflict` | the list of tags, the list of what refers to an image, or a tag that a platform is added to, was changed by another writer 10 times in a row; what was written under a digest is there, and is not listed |
| `unversioned` | the store says no version of the list of tags, so it is not changed |
| `read-only` | a registry that was opened to be read was asked to publish or to sign |
| `invalid-entry` | an entry of a layer is not one: its path, its mode or its target |
| `duplicate-entry` | a path is given twice among the entries of a layer |
| `invalid-hard-link` | a hard link is to what is not a regular file of the layer that is before it |
| `not-a-directory` | an entry of a layer is in something that is not a directory |
| `invalid-layer` | a layer that somebody else made is not a tar that can be read |
| `unsupported-layer` | a layer is of a media type that is not read: neither a tar nor one compressed with gzip or zstd |
| `not-a-file` | what is at a path of an image is a directory or a link, where a regular file was asked for |
| `symlink-loop` | resolving a path followed more than 40 symbolic links |
| `no-passwd` | a user was asked for by name, and the image has no `/etc/passwd` |
| `no-group` | a group was asked for by name, and the image has no `/etc/group` |
| `unknown-user` | a user is not in the image's `/etc/passwd` |
| `unknown-group` | a group is not in the image's `/etc/group` |
| `invalid-passwd` | the image's `/etc/passwd` has a line that is not one |
| `invalid-group` | the image's `/etc/group` has a line that is not one |
| `invalid-config` | the configuration of an image is not one, or does not say what is asked of it |
| `wrong-platform` | a base image is for another platform than the one that is built |
| `duplicate-platform` | two manifests of one index are for the same platform |
| `tag-required` | a platform was to be added to a reference by digest: it is a tag that is changed |
| `invalid-envelope` | bytes are not the envelope of a Notary Project signature |
| `unsupported-signature` | a signature is of a kind that is not verified here; nothing says it is not a good one |
| `wrong-target` | a signature is of something else than the image |
| `wrong-publisher` | a signer is certified for another domain than the publisher of the image |
| `signature-expired` | the signer said what it signed is not to be used from a time on, and that time has come |
| `certificate-expired` | with the roots alone, a certificate of the signer's chain is no longer valid |
| `not-signed` | nothing that refers to an image is a signature |
| `no-valid-signature` | an image has signatures, none holds, and why differs among them; where it does not, the code is that reason's |
| `unsupported-key` | a key is not ECDSA P-256, and does not sign an image |
| `invalid-signer` | a signer's key and its chain do not go together, or the chain is not valid at the time of signing |
| `io` | reading or writing a file failed; the message names it |

An error of the store's has the code ostore gave it: `invalid-store`, `invalid-key`,
`access-denied`, `no-credentials`, `unsupported` or `io`.

An error of opki's, of a publisher's trust, of a certificate or of a signature, has the code
opki gave it. Those a signature is refused with are `certificate`, `profile`,
`trust-domain-mismatch`, `certificate-not-found`, `wrong-role`, `root-not-listed`,
`publisher-mismatch`, `chain`, `algorithm-mismatch`, `signed-in-future`,
`not-valid-at-signing`, `trust-expired` and `bad-signature`, and what a lookup in DNS gives, as
`no-opki-records`, `lookup`, `bogus` and `unsigned`. Some of opki's codes are also codes here,
of the same meaning: `invalid-name`, `invalid-digest`, `digest-mismatch` and `io`.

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

And one thing more, which only some clients need:

- **Answer a manifest with the header `Docker-Content-Digest`.** A client asks for a tag with
  `HEAD` and reads that header. Docker, podman, containerd, skopeo and crane do without it:
  they get the manifest and take its digest themselves. Apple's `container` does not, and
  refuses a registry that does not send it.
  - An object store does not send the header, but it sends what a manifest was written with,
    its digest as the metadata `dockercontentdigest`, as a header of its own:

    | Store | The header it sends |
    |---|---|
    | S3 | `x-amz-meta-dockercontentdigest` |
    | Google Cloud Storage | `x-goog-meta-dockercontentdigest` |
    | Azure Blob Storage | `x-ms-meta-dockercontentdigest` |

  - So one rule in what serves the store makes the header: where a response has the store's
    header, its value is sent as `Docker-Content-Digest` as well. In front of S3, that is a
    rule of the CDN that copies the response header `x-amz-meta-dockercontentdigest` to
    `Docker-Content-Digest`. The rule names the store's header, so it is a rule for what is
    behind it, and another store needs another.
  - **Shown in front of S3 and of Azure Blob Storage:** with a function of the CDN in the
    one and a rule of Front Door in the other, Apple's `container` pulled and ran an image
    that was published here. Google Cloud's load balancer sends the store's header on and has
    no rule that makes another of it. `docs/Serving.md` has how each is set up.
  - **The name is one word** because Azure's metadata takes no hyphen and a rule of Front
    Door takes no underscore: with one, the rule's own text is sent as the header, and
    Docker and containerd, which check the header where it is sent, then fail.
  - A directory keeps no metadata, so what serves one works the digest out itself, or does
    without the clients that need it.

There is no authentication beyond what the store, or what serves it, has.
