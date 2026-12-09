"""Serve the STL UI and its native Mesh Mix-S2C engine on loopback."""

import argparse
import base64
from http import HTTPStatus
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Lock, Timer

ROOT = Path(__file__).resolve().parent.parent
ENGINE = ROOT / "engine" / "mmm_engine.py"
MAX_INPUT = 84 + 50 * 1_000_000
JOB_TIMEOUT = 30 * 60
PUBLIC_FILES = {
    "LICENSE", "NOTICE.md", "THIRD_PARTY_NOTICES.md", "web", "web/index.html",
    "web/app.js", "web/style.css", "web/rust-engine.js", "web/rust-worker.js",
    "web/gpu-preview.js", "web/samples/block.stl",
}
DESKTOP_JOB = Lock()


def json_bytes(data):
    return json.dumps(data, separators=(",", ":")).encode("utf-8") + b"\n"


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(ROOT), **kwargs)

    def setup(self):
        self.request.settimeout(30)
        super().setup()

    def send_error_json(self, status, message):
        self.send_payload(status, {"error": message})

    def send_payload(self, status, payload):
        body = json_bytes(payload)
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def local_host(self):
        host = self.headers.get("Host")
        port = self.server.server_port
        return host if host in (f"127.0.0.1:{port}", f"localhost:{port}") else None

    def send_head(self):
        if not self.local_host():
            self.send_error(HTTPStatus.FORBIDDEN)
            return None
        route = self.path.partition("?")[0]
        if route == "/api/engine":
            body = json_bytes({"desktop": True})
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(body)
            return None
        if route == "/":
            self.send_response(HTTPStatus.FOUND)
            self.send_header("Location", "/web/")
            self.end_headers()
            return None

        target = Path(self.translate_path(self.path)).resolve()
        if target.is_relative_to(ROOT):
            rel = target.relative_to(ROOT)
            parent = rel.parent.as_posix()
            if (rel.as_posix() in PUBLIC_FILES
                    or (parent in ("engine/mmm", "engine/mms2c") and rel.suffix == ".py")
                    or (parent == "web/runtime" and rel.suffix in (".mjs", ".wasm", ".zip", ".json", ".whl"))
                    or (parent == "web/rust-engine" and rel.suffix in (".js", ".wasm", ".d.ts"))
                    or (parent == "web/gpu-engine" and rel.suffix in (".js", ".wasm", ".d.ts"))):
                if rel.suffix == ".wasm":
                    return self.send_wasm(target)
                return super().send_head()
        self.send_error(HTTPStatus.NOT_FOUND)
        return None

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

    def do_POST(self):
        host = self.local_host()
        if not host or self.headers.get("Origin") != f"http://{host}":
            self.send_error_json(HTTPStatus.FORBIDDEN, "Conversion is only available from this local page.")
            return
        if self.path != "/api/convert":
            self.send_error_json(HTTPStatus.NOT_FOUND, "Conversion endpoint unavailable.")
            return
        if self.headers.get_content_type() != "application/octet-stream" or self.headers.get("Transfer-Encoding"):
            self.send_error_json(HTTPStatus.UNSUPPORTED_MEDIA_TYPE, "Send an STL file as bytes.")
            return
        length = self.headers.get("Content-Length", "")
        if not length.isascii() or not length.isdecimal() or len(length) > 10:
            self.send_error_json(HTTPStatus.LENGTH_REQUIRED, "A file length is required.")
            return
        size = int(length)
        if size <= 0:
            self.send_error_json(HTTPStatus.BAD_REQUEST, "The STL file is empty.")
            return
        if size > MAX_INPUT:
            self.send_error_json(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, "The STL file exceeds 50 MB.")
            return
        if not DESKTOP_JOB.acquire(blocking=False):
            self.send_error_json(HTTPStatus.CONFLICT, "The desktop engine is busy. Try again after the current job finishes.")
            return
        try:
            with TemporaryDirectory(prefix="mesh-mix-web-") as directory:
                source = Path(directory) / "part.stl"
                try:
                    with source.open("wb") as stream:
                        while size:
                            data = self.rfile.read(min(size, 1024 * 1024))
                            if not data:
                                raise EOFError
                            stream.write(data)
                            size -= len(data)
                except (EOFError, TimeoutError):
                    self.send_error_json(HTTPStatus.BAD_REQUEST, "The STL transfer ended before the file was received.")
                    return
                except OSError:
                    self.send_error_json(HTTPStatus.INSUFFICIENT_STORAGE, "Unable to save the temporary STL on this device.")
                    return
                self.stream_conversion(source, source.with_suffix(".step"))
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            pass
        finally:
            DESKTOP_JOB.release()

    def stream_conversion(self, source, output):
        command = [sys.executable, "-X", "utf8", str(ENGINE), "convert", str(source),
                   "-o", str(output), "--preset", "auto", "--json"]
        try:
            process = subprocess.Popen(command, cwd=source.parent, stdin=subprocess.DEVNULL,
                                       stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")
        except OSError:
            self.send_error_json(HTTPStatus.SERVICE_UNAVAILABLE, "Unable to start the desktop engine.")
            return

        timer = Timer(JOB_TIMEOUT, process.kill)
        timer.daemon = True
        timer.start()
        result = None
        error = "The desktop engine stopped before producing a STEP file."
        try:
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "application/x-ndjson; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            with process.stdout:
                for line in process.stdout:
                    try:
                        event = json.loads(line)
                    except ValueError:
                        continue
                    kind = event.get("event")
                    if kind == "stage" and event.get("stage"):
                        self.wfile.write(json_bytes({"type": "stage", "message": event["stage"]}))
                    elif kind == "error":
                        error = event.get("message", error)
                    elif kind == "result":
                        result = event
            if process.wait() != 0 or result is None or not output.is_file():
                self.wfile.write(json_bytes({"type": "error", "message": error}))
                return
            with output.open("rb") as step:
                while chunk := step.read(48 * 1024):
                    self.wfile.write(json_bytes({"type": "step", "data": base64.b64encode(chunk).decode("ascii")}))
            metrics = {key: result.get(key) for key in ("valid", "checked", "check_ok", "solids", "faces")}
            self.wfile.write(json_bytes({"type": "result", "metrics": metrics}))
        finally:
            timer.cancel()
            if process.poll() is None:
                process.kill()
            process.wait()
            process.stdout.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    check = subprocess.run([sys.executable, "-X", "utf8", str(ENGINE), "selfcheck"],
                           capture_output=True, text=True, encoding="utf-8")
    if check.returncode:
        sys.exit("Install the native engine dependencies from requirements.txt in this Python environment.\n"
                 + check.stdout + check.stderr)
    with ThreadingHTTPServer(("127.0.0.1", args.port), Handler) as server:
        print(f"Mesh Mix-S2C desktop engine at http://127.0.0.1:{server.server_port}/web/", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
