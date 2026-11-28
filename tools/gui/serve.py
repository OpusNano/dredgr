"""The GUI's development server (docs/GUI.md, G0b, U-3): serves gui/ and passes dredgr's own routes
to dredgr, so the GUI runs as it will once dredgr serves it itself (landing, after v1). Temporary
scaffolding: deleted at landing. Python standard library only.

    RIG_NS=gui rig/in.sh python3 -I tools/gui/serve.py [--listen 127.0.0.1:9797]
        [--upstream http://127.0.0.1:9696] [--url-base /base] [--root gui]

How it mirrors dredgr (crates/dredgr-server/src/api.rs, `handle`):
- A path outside the URL base is 404, as dredgr answers it.
- dredgr's routes go to dredgr unchanged (`DREDGR_ROUTES`: the native API under /dredgr/v1, /ping,
  the feeds and the grabs), every method, with the browser's Host header, so the links dredgr
  builds point here as they will point at dredgr. The answer is streamed back as it comes (a
  server-sent event reaches the browser the moment dredgr writes it); hop-by-hop headers dropped.
- Every other GET or HEAD is the GUI (dredgr's 404 arm at landing): a file of the root, `/` its
  index.html (the bare URL base, `/base`, redirected to `/base/`, where the GUI's relative URLs hold), an extensionless path index.html too (deep links, should the router use paths). Other
  methods there are 404, as dredgr answers them.
- The GUI's headers as dredgr will send them: `CSP` below, nosniff, no referrer, the opener policy;
  gzip when accepted (Vary), an ETag per representation, `no-cache` (dev: every file revalidated,
  304 when unchanged; at landing only index.html, the hashed assets immutable).
- dredgr unreachable or failing mid-answer: the browser's connection is closed without an answer,
  which is what a browser sees when dredgr itself is down (the GUI must handle that, not a 502).

dredgr may also be reached through a unix socket (`make_server`'s upstream a path, not a (host, port)):
tools/gui/shots.py's warm scenarios (tools/gui/warm.py, U-27) run in namespaces of their own, each
dredgr behind tools/gui/bridge.py's namespace half.

Refuses to run outside a rig namespace (DREDGR_CONTAINED, set by rig/contain-check.sh); the tests
(tools/gui/serve_test.py) build the server in-process with `make_server`.
"""

import argparse
import gzip
import hashlib
import http.client
import http.server
import os
import pathlib
import re
import socket
import sys
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]

CSP = ("default-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'self'; "
       "frame-ancestors 'none'")
GUI_HEADERS = (
    ("Content-Security-Policy", CSP),
    ("X-Content-Type-Options", "nosniff"),
    ("Referrer-Policy", "no-referrer"),
    ("Cross-Origin-Opener-Policy", "same-origin"),
)

# dredgr's routes after the URL base (api.rs `handle`): the native API, the health ping, an
# indexer's feed (`/{id}/api`, `/api/v1/indexer/{id}/newznab`) and its grabs (`/{id}/download`).
# dredgr matches the shape before it checks the id, so any segment counts here as well.
DREDGR_ROUTES = re.compile(r"^(/dredgr/v1(/.*)?|/ping|/[^/]+/(api|download)|/api/v1/indexer/[^/]+/newznab)/*$")

TYPES = {
    ".html": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".json": "application/json",
    ".svg": "image/svg+xml",
    ".png": "image/png",
    ".ico": "image/x-icon",
    ".webmanifest": "application/manifest+json",
    ".txt": "text/plain; charset=utf-8",
}
COMPRESSIBLE = {".html", ".css", ".js", ".json", ".svg", ".webmanifest", ".txt"}

# Hop-by-hop headers (RFC 9110 7.6.1), never passed on; plus those a `Connection` header names.
HOP = {"connection", "keep-alive", "proxy-connection", "proxy-authenticate", "proxy-authorization",
       "te", "trailer", "transfer-encoding", "upgrade"}

UPSTREAM_TIMEOUT = 600  # s; a search ends at dredgr's own deadline, well before
CLIENT_TIMEOUT = 120    # s; an idle keep-alive connection from the browser is closed after it


def hop_headers(headers):
    named = {t.strip().lower() for v in headers.get_all("Connection") or [] for t in v.split(",")}
    return HOP | named


class UnixConnection(http.client.HTTPConnection):
    """HTTP to dredgr through a unix socket (a warm scenario's bridge, U-27)."""

    def __init__(self, path, timeout):
        super().__init__("localhost", timeout=timeout)
        self.unix_path = path

    def connect(self):
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(self.timeout)
        try:
            s.connect(self.unix_path)
        except OSError:
            s.close()
            raise
        self.sock = s


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "dredgr-gui-dev"
    timeout = CLIENT_TIMEOUT

    # Set by make_server.
    root: pathlib.Path
    upstream: tuple  # (host, port), or a unix socket's path
    url_base: str
    quiet: bool

    def log_message(self, fmt, *args):
        if not self.quiet:
            sys.stderr.write("serve: %s %s\n" % (self.address_string(), fmt % args))

    def version_string(self):
        return self.server_version

    def do_GET(self):
        self.route()

    def do_HEAD(self):
        self.route()

    def do_POST(self):
        self.route()

    def do_PUT(self):
        self.route()

    def do_PATCH(self):
        self.route()

    def do_DELETE(self):
        self.route()

    def do_OPTIONS(self):
        self.route()

    def route(self):
        path = urllib.parse.urlsplit(self.path).path
        if not path.startswith(self.url_base) or (self.url_base and path[len(self.url_base):][:1] not in ("", "/")):
            return self.empty(404)
        rest = path[len(self.url_base):] or "/"
        if DREDGR_ROUTES.match(rest):
            return self.proxy()
        if self.command not in ("GET", "HEAD"):
            return self.empty(404)
        if self.url_base and path == self.url_base:
            # The GUI's document is {base}/: its relative URLs (assets, dredgr/v1/) resolve under the
            # base only from there (U-7). dredgr does the same at landing.
            q = urllib.parse.urlsplit(self.path).query
            return self.redirect(self.url_base + "/" + ("?" + q if q else ""))
        return self.static(rest)

    def redirect(self, location):
        self.send_response(308)
        self.send_header("Location", location)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def empty(self, status):
        self.drain_body()
        self.send_response(status)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def drain_body(self):
        """Reads a request body nobody uses, so the connection stays usable."""
        n = int(self.headers.get("Content-Length") or 0)
        while n > 0:
            got = len(self.rfile.read(min(n, 65536)))
            n = n - got if got else 0
        if "chunked" in (self.headers.get("Transfer-Encoding") or "").lower():
            self.read_chunked()

    # The GUI's files.

    def static(self, rest):
        rel = urllib.parse.unquote(rest).lstrip("/")
        parts = [p for p in rel.split("/") if p]
        if any(p.startswith(".") or "\\" in p or "\0" in p for p in parts):
            return self.empty(404)
        f = self.root.joinpath(*parts) if parts else self.root / "index.html"
        if f.is_dir():
            f = f / "index.html"
        if not f.is_file() and parts and "." not in parts[-1]:
            f = self.root / "index.html"  # a deep link
        try:
            f = f.resolve(strict=True)
            f.relative_to(self.root)
            data = f.read_bytes()
        except (OSError, ValueError):
            return self.empty(404)
        ext = f.suffix.lower()
        tag = hashlib.sha256(data).hexdigest()[:20]
        gz = ext in COMPRESSIBLE and accepts_gzip(self.headers.get("Accept-Encoding", ""))
        if gz:
            data, tag = gzip.compress(data, 9, mtime=0), tag + "-gz"
        etag = f'"{tag}"'
        fresh = etag in [t.strip().removeprefix("W/") for t in self.headers.get("If-None-Match", "").split(",")]
        self.send_response(304 if fresh else 200)
        for k, v in GUI_HEADERS:
            self.send_header(k, v)
        self.send_header("Cache-Control", "no-cache")
        self.send_header("ETag", etag)
        if ext in COMPRESSIBLE:
            self.send_header("Vary", "Accept-Encoding")
        if fresh:
            return self.end_headers()
        self.send_header("Content-Type", TYPES.get(ext, "application/octet-stream"))
        if gz:
            self.send_header("Content-Encoding", "gzip")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    # dredgr's routes.

    def read_chunked(self):
        out = bytearray()
        while True:
            size = int(self.rfile.readline(1024).split(b";")[0].strip() or b"0", 16)
            if size == 0:
                while self.rfile.readline(65537) not in (b"\r\n", b"\n", b""):
                    pass  # trailers
                return bytes(out)
            out += self.rfile.read(size)
            self.rfile.readline(3)

    def proxy(self):
        if "chunked" in (self.headers.get("Transfer-Encoding") or "").lower():
            body = self.read_chunked()
        else:
            n = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(n) if n else None
        drop = hop_headers(self.headers) | {"content-length", "expect"}
        headers = [(k, v) for k, v in self.headers.items() if k.lower() not in drop]
        if body is not None:
            headers.append(("Content-Length", str(len(body))))
        if isinstance(self.upstream, (str, pathlib.Path)):
            up = UnixConnection(str(self.upstream), UPSTREAM_TIMEOUT)
        else:
            up = http.client.HTTPConnection(*self.upstream, timeout=UPSTREAM_TIMEOUT)
        try:
            up.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
            for k, v in headers:
                up.putheader(k, v)
            up.endheaders(body)
            r = up.getresponse()
        except OSError as e:
            self.log_message("dredgr unreachable (%s): connection closed", e)
            up.close()
            return self.abort()
        try:
            self.relay(r)
        except (OSError, http.client.HTTPException) as e:
            self.log_message("relay failed (%s): connection closed", e)
            self.abort()
        finally:
            up.close()

    def relay(self, r):
        self.send_response_only(r.status, r.reason)
        self.send_header("Date", self.date_time_string())
        drop = hop_headers(r.headers) | {"date", "server"}
        for k, v in r.headers.items():
            if k.lower() not in drop:
                self.send_header(k, v)
        bodiless = self.command == "HEAD" or r.status in (204, 304) or 100 <= r.status < 200
        length = r.getheader("Content-Length")
        chunked = not bodiless and length is None
        if chunked:
            self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        self.wfile.flush()
        if bodiless:
            return
        sent = 0
        while True:
            # read1: what has arrived, at most this much, without waiting for more.
            piece = r.read1(65536)
            if not piece:
                break
            sent += len(piece)
            self.wfile.write(b"%x\r\n%s\r\n" % (len(piece), piece) if chunked else piece)
            self.wfile.flush()
        if length is not None and sent != int(length):
            raise OSError(f"dredgr's answer ended after {sent} of {length} bytes")
        if chunked:
            self.wfile.write(b"0\r\n\r\n")
            self.wfile.flush()

    def abort(self):
        """Closes the browser's connection without (the rest of) an answer."""
        self.close_connection = True
        try:
            self.connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def accepts_gzip(header):
    for item in header.split(","):
        name, _, params = item.strip().partition(";")
        if name.strip().lower() in ("gzip", "*"):
            q = re.search(r"q\s*=\s*([0-9.]+)", params)
            return not q or float(q.group(1)) > 0
    return False


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def handle_error(self, request, client_address):
        # A browser dropping its keep-alive connection (a closed tab or test context) is no error.
        if isinstance(sys.exc_info()[1], (ConnectionResetError, BrokenPipeError)):
            return
        super().handle_error(request, client_address)


def make_server(listen, upstream, url_base="", root=ROOT / "gui", quiet=False):
    """The server, not yet serving: `listen` as (host, port), `upstream` as (host, port) or a unix
    socket's path."""
    url_base = "/" + url_base.strip("/") if url_base.strip("/") else ""
    handler = type("BoundHandler", (Handler,), {
        "root": pathlib.Path(root).resolve(), "upstream": upstream, "url_base": url_base, "quiet": quiet})
    return Server(listen, handler)


def host_port(s, what):
    u = urllib.parse.urlsplit(s if "//" in s else "//" + s)
    if not u.hostname or not u.port or (u.scheme not in ("", "http")) or u.path not in ("", "/"):
        sys.exit(f"{what}: expected host:port{' or http://host:port' if what == '--upstream' else ''}, got {s!r}")
    return u.hostname, u.port


def main():
    ap = argparse.ArgumentParser(description="The GUI's development server (docs/GUI.md, G0b).")
    ap.add_argument("--listen", default="127.0.0.1:9797")
    ap.add_argument("--upstream", default="http://127.0.0.1:9696", help="dredgr, plain HTTP")
    ap.add_argument("--url-base", default="", help="dredgr's --url-base, the same here")
    ap.add_argument("--root", default=str(ROOT / "gui"))
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()
    if os.environ.get("DREDGR_CONTAINED") != "1":
        sys.exit("refusing: run inside a rig namespace (RIG_NS=gui rig/in.sh ...)")
    srv = make_server(host_port(a.listen, "--listen"), host_port(a.upstream, "--upstream"), a.url_base, a.root, a.quiet)
    h, p = srv.server_address[:2]
    print(f"serve: http://{h}:{p}{srv.RequestHandlerClass.url_base}/ -> dredgr at {a.upstream}, GUI from {a.root}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
