"""Serve the browser UI and its precompressed Wasm on loopback."""

import argparse
from http import HTTPStatus
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_FILES = {
    "index.html", "app.js", "frame-guard.js", "style.css", "gpu-preview.js",
    "rust-engine.js", "rust-worker.js", "mesh-preview.js", "favicon.png",
}
VENDOR_FILES = {
    "web/vendor/meshoptimizer/meshopt_simplifier.js",
    "web/vendor/meshoptimizer/LICENSE.md",
}
APP_DIRECTORIES = {"samples", "rust-engine", "gpu-engine", "tests"}
PUBLIC_FILES = {"LICENSE", "NOTICE.md", "THIRD_PARTY_NOTICES.md", ".well-known/security.txt"}


def public_path(rel):
    """Only the browser app, its test inputs and legal files are served."""
    if rel.as_posix() == "web":
        return True
    if rel.as_posix() in PUBLIC_FILES or rel.as_posix() in VENDOR_FILES:
        return True
    parts = rel.parts
    if len(parts) < 2:
        return False
    if parts[0] == "web":
        if len(parts) == 2 and parts[1] in APP_FILES:
            return True
        return parts[1] in APP_DIRECTORIES
    if parts[0] == "output" and parts[1] == "playwright":
        return True
    return parts[0] == "tests" and parts[1] == "models"


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(ROOT), **kwargs)

    def setup(self):
        self.request.settimeout(30)
        super().setup()

    def end_headers(self):
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Frame-Options", "DENY")
        self.send_header(
            "Permissions-Policy",
            "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
        )
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; "
            "style-src 'self'; img-src 'self' data:; font-src 'self'; "
            "connect-src 'self'; worker-src 'self'; child-src 'self'; "
            "media-src 'none'; object-src 'none'; frame-src 'none'; "
            "frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        )
        super().end_headers()

    def local_host(self):
        host = self.headers.get("Host")
        port = self.server.server_port
        return host in (f"127.0.0.1:{port}", f"localhost:{port}")

    def send_head(self):
        if not self.local_host():
            self.send_error(HTTPStatus.FORBIDDEN)
            return None
        route = self.path.partition("?")[0]
        if route == "/":
            self.send_response(HTTPStatus.FOUND)
            self.send_header("Location", "/web/")
            self.end_headers()
            return None
        target = Path(self.translate_path(self.path)).resolve()
        if not target.is_relative_to(ROOT):
            self.send_error(HTTPStatus.NOT_FOUND)
            return None
        rel = target.relative_to(ROOT)
        if not public_path(rel):
            self.send_error(HTTPStatus.NOT_FOUND)
            return None
        if target.suffix == ".wasm":
            return self.send_wasm(target)
        return super().send_head()

    def send_wasm(self, target):
        """Serve the precompressed wasm when the client accepts it."""
        accept = self.headers.get("Accept-Encoding", "").lower()
        chosen = None
        if "br" in accept:
            candidate = target.with_name(target.name + ".br")
            if candidate.is_file():
                chosen = (candidate, "br")
        if chosen is None and "gzip" in accept:
            candidate = target.with_name(target.name + ".gz")
            if candidate.is_file():
                chosen = (candidate, "gzip")
        path, encoding = chosen if chosen is not None else (target, None)
        try:
            modified = path.stat().st_mtime
            stream = path.open("rb")
        except OSError:
            self.send_error(HTTPStatus.NOT_FOUND)
            return None
        if self.headers.get("If-Modified-Since") == self.date_time_string(modified):
            self.send_response(HTTPStatus.NOT_MODIFIED)
            self.send_header("Vary", "Accept-Encoding")
            self.end_headers()
            stream.close()
            return None
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "application/wasm")
        if encoding is not None:
            self.send_header("Content-Encoding", encoding)
            self.send_header("Vary", "Accept-Encoding")
        self.send_header("Content-Length", str(path.stat().st_size))
        self.send_header("Last-Modified", self.date_time_string(modified))
        self.send_header("Cache-Control", "public, max-age=0, must-revalidate")
        self.end_headers()
        return stream

    def list_directory(self, path):
        self.send_error(HTTPStatus.NOT_FOUND)
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", args.port), Handler) as server:
        print(f"STL2STEP Browser at http://127.0.0.1:{server.server_port}/web/", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
