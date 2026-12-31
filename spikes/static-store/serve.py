"""A file server that does what an object store behind HTTPS does: each
object as it is, with the media type it was given when written. Nothing of a
registry is here: no Docker-Content-Digest, no choosing by Accept."""
import json, os, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote
root = sys.argv[1]
PING = os.environ.get("PING", "200")            # what /v2/ answers
REFERRERS = os.environ.get("REFERRERS", "on")   # whether referrers/ is there
class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def answer(self, body):
        path = unquote(self.path.split("?")[0])
        print(self.command, self.path, "| accept:", (self.headers.get("Accept") or "")[:60], flush=True)
        if path in ("/v2", "/v2/"):
            data, kind, code = b"{}", "application/json", int(PING)
        else:
            file = os.path.normpath(os.path.join(root, path.lstrip("/")))
            gone = "/referrers/" in path and REFERRERS != "on"
            if not file.startswith(root) or not os.path.isfile(file) or gone:
                data, kind, code = b"<Error><Code>NoSuchKey</Code></Error>", "application/xml", 404
            else:
                data, code = open(file, "rb").read(), 200
                kind = "application/octet-stream"
                if "/manifests/" in path or "/referrers/" in path:
                    kind = json.loads(data)["mediaType"]    # as set on the object when it was written
                elif "/tags/" in path:
                    kind = "application/json"
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if body: self.wfile.write(data)
    def do_GET(self): self.answer(True)
    def do_HEAD(self): self.answer(False)
ThreadingHTTPServer(("0.0.0.0", 8080), H).serve_forever()
