#!/usr/bin/env python3
"""A stand-in IPFS gateway on loopback for the registry's index and
manifests, as pins/registry/ holds them, before 6529's IPFS origin has
them: an index that `6529-ai-cli registry build` has just made, and the
manifests it names.

    registry-standin.py pins/registry [PORT]

It answers GET /ipfs/<CID> with the file of pins/registry whose raw block
has that CID, index.json or a file of manifests/, and 404 for any other
CID, such as a model file's. List it in [registry] gateways after the
real gateway, which sends the model files; the service tries the
gateways in order, and checks every block against its CID. It listens on
127.0.0.1 alone, at PORT or 47811. Standard library only (Python 3.9 or
later).
"""

import base64
import hashlib
import http.server
import pathlib
import sys

# CIDv1, the raw codec, SHA2-256 and its 32 bytes, before the digest.
PREFIX = bytes([0x01, 0x55, 0x12, 0x20])


def raw_cid(data):
    """The CID of `data` as one raw block, in base32 as IPFS writes it."""
    digest = hashlib.sha256(data).digest()
    return "b" + base64.b32encode(PREFIX + digest).decode().lower().rstrip("=")


def blocks(folder):
    """Each file the stand-in serves, by its CID."""
    files = [folder / "index.json", *sorted((folder / "manifests").glob("*.json"))]
    return {raw_cid(f.read_bytes()): f for f in files if f.is_file()}


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    folder = pathlib.Path(sys.argv[1])
    port = int(sys.argv[2]) if len(sys.argv) == 3 else 47811
    served = blocks(folder)
    if not served:
        sys.exit(f"registry-standin.py: {folder} holds no index.json and no manifests/")

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            path = served.get(self.path.removeprefix("/ipfs/").split("?")[0]) if self.path.startswith("/ipfs/") else None
            if path is None:
                self.send_error(404)
                return
            data = path.read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "application/vnd.ipld.raw")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, fmt, *args):
            sys.stderr.write("registry-standin: " + fmt % args + "\n")

    index = next((cid for cid, f in served.items() if f.name == "index.json"), None)
    print(f"registry-standin.py: {len(served)} blocks on 127.0.0.1:{port}; the index is {index}", flush=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()


if __name__ == "__main__":
    main()
