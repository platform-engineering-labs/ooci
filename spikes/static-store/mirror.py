"""Copy one image, and what refers to it, out of a registry into files laid
out as the registry's own paths."""
import hashlib, json, os, sys, urllib.request
src, name, out = sys.argv[1], sys.argv[2], sys.argv[3]
ACCEPT = ", ".join(["application/vnd.oci.image.index.v1+json", "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json", "application/vnd.docker.distribution.manifest.v2+json"])
base = os.path.join(out, "v2", name)
def get(path):
    req = urllib.request.Request(f"{src}/v2/{name}/{path}", headers={"Accept": ACCEPT})
    return urllib.request.urlopen(req).read()
def put(kind, ref, data):
    os.makedirs(os.path.join(base, kind), exist_ok=True)
    open(os.path.join(base, kind, ref), "wb").write(data)
seen = set()
def manifest(ref):
    data = get(f"manifests/{ref}")
    digest = "sha256:" + hashlib.sha256(data).hexdigest()
    put("manifests", ref, data); put("manifests", digest, data)
    if digest in seen: return digest
    seen.add(digest)
    doc = json.loads(data)
    for child in doc.get("manifests", []): manifest(child["digest"])
    for blob in [doc.get("config")] + doc.get("layers", []):
        if blob and blob["digest"] not in seen:
            seen.add(blob["digest"]); put("blobs", blob["digest"], get(f"blobs/{blob['digest']}"))
    return digest
tags = json.loads(get("tags/list"))["tags"]
for tag in tags:
    digest = manifest(tag)
    if tag.startswith("sha256-"):
        # what refers to an image, as the path a client asks for it by
        put("referrers", "sha256:" + tag[len("sha256-"):], open(os.path.join(base, "manifests", tag), "rb").read())
put("tags", "list", json.dumps({"name": name, "tags": [t for t in tags if not t.startswith("sha256-")]}).encode())
os.makedirs(os.path.join(out, "v2"), exist_ok=True)
print(len(seen), "objects for", tags)
