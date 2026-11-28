"""Tests of the GUI's development server (tools/gui/serve.py, G0b, U-3), in-process against a fake
dredgr on loopback (no dredgr, no indexer config, so not in a namespace). Run by tools/gui/check.sh:

    python3 -I tools/gui/serve_test.py
"""

import gzip
import http.client
import http.server
import json
import os
import pathlib
import shutil
import socket
import sys
import tempfile
import threading
import unittest

sys.dont_write_bytecode = True  # no __pycache__ in tools/gui/: the loop needs a clean checkout
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import serve  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]


class Upstream(http.server.BaseHTTPRequestHandler):
    """A fake dredgr: records each request, answers by path."""
    protocol_version = "HTTP/1.1"
    seen = []
    release = threading.Event()  # the streaming answer's second event waits for it

    def log_message(self, *a):
        pass

    def answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n) if n else b""
        Upstream.seen.append({"method": self.command, "path": self.path, "headers": dict(self.headers.items()),
                              "raw_headers": [k.lower() for k in self.headers.keys()], "body": body})
        p = self.path.split("?")[0]
        if p.endswith("/stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for i, ev in enumerate((b"event: indexer\ndata: {\"id\":1}\n\n", b"event: end\ndata: {}\n\n")):
                if i:
                    Upstream.release.wait(10)
                self.wfile.write(b"%x\r\n%s\r\n" % (len(ev), ev))
                self.wfile.flush()
            self.wfile.write(b"0\r\n\r\n")
            return
        if p.endswith("/short"):
            self.send_response(200)
            self.send_header("Content-Length", "100")
            self.end_headers()
            self.wfile.write(b"0123456789")
            self.wfile.flush()
            self.close_connection = True
            return
        status = 401 if p.endswith("/denied") else 200
        out = json.dumps({"path": self.path}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/problem+json" if status == 401 else "application/json")
        self.send_header("Connection", "keep-alive, X-Hop")
        self.send_header("X-Hop", "dropped")
        self.send_header("X-Kept", "kept")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(out)

    do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = do_HEAD = answer


def start(srv):
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class ServeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        scratch = ROOT / ".scratch" / "gui"
        scratch.mkdir(parents=True, exist_ok=True)
        cls.tmp = pathlib.Path(tempfile.mkdtemp(prefix="serve-test-", dir=scratch))
        cls.root = cls.tmp / "gui"
        (cls.root / "sub").mkdir(parents=True)
        (cls.root / "index.html").write_text("<!doctype html><title>t</title>" + "x" * 2000)
        (cls.root / "app.js").write_text("export const a = 1;\n" * 200)
        (cls.root / "sub" / "logo.png").write_bytes(b"\x89PNG\r\n\x1a\n" + b"\0" * 64)
        (cls.root / ".secret").write_text("no")
        (cls.tmp / "outside.txt").write_text("outside")
        os.symlink(cls.tmp / "outside.txt", cls.root / "escape.txt")
        cls.up = start(http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream))
        cls.upstream = ("127.0.0.1", cls.up.server_address[1])
        cls.srv = start(serve.make_server(("127.0.0.1", 0), cls.upstream, "", cls.root, quiet=True))
        cls.based = start(serve.make_server(("127.0.0.1", 0), cls.upstream, "/dr/", cls.root, quiet=True))
        cls.down = start(serve.make_server(("127.0.0.1", 0), ("127.0.0.1", free_port()), "", cls.root, quiet=True))

    @classmethod
    def tearDownClass(cls):
        for s in (cls.srv, cls.based, cls.down, cls.up):
            s.shutdown()
            s.server_close()
        shutil.rmtree(cls.tmp)

    def setUp(self):
        Upstream.seen.clear()

    def req(self, path, method="GET", headers=None, body=None, srv=None, conn=None):
        c = conn or http.client.HTTPConnection("127.0.0.1", (srv or self.srv).server_address[1], timeout=10)
        try:
            c.request(method, path, body=body, headers=headers or {})
            r = c.getresponse()
            return r, r.read()
        finally:
            if conn is None:
                c.close()

    # The GUI's files.

    def test_index_and_headers(self):
        r, data = self.req("/")
        self.assertEqual(r.status, 200)
        self.assertTrue(data.startswith(b"<!doctype html>"))
        self.assertEqual(r.getheader("Content-Type"), "text/html; charset=utf-8")
        self.assertEqual(r.getheader("Content-Security-Policy"), serve.CSP)
        self.assertIn("default-src 'self'", serve.CSP)
        self.assertIn("img-src 'self' data:", serve.CSP)
        self.assertIn("frame-ancestors 'none'", serve.CSP)
        self.assertNotIn("unsafe", serve.CSP)
        self.assertEqual(r.getheader("X-Content-Type-Options"), "nosniff")
        self.assertEqual(r.getheader("Referrer-Policy"), "no-referrer")
        self.assertEqual(r.getheader("Cache-Control"), "no-cache")
        self.assertIsNone(r.getheader("Content-Encoding"))  # not asked for

    def test_gzip_etag_304(self):
        r, data = self.req("/app.js", headers={"Accept-Encoding": "gzip, deflate, br"})
        self.assertEqual(r.getheader("Content-Encoding"), "gzip")
        self.assertEqual(r.getheader("Vary"), "Accept-Encoding")
        self.assertEqual(r.getheader("Content-Type"), "text/javascript; charset=utf-8")
        self.assertEqual(gzip.decompress(data), (self.root / "app.js").read_bytes())
        self.assertLess(len(data), 200)
        etag = r.getheader("ETag")
        r2, data2 = self.req("/app.js", headers={"Accept-Encoding": "gzip", "If-None-Match": etag})
        self.assertEqual((r2.status, data2), (304, b""))
        self.assertEqual(r2.getheader("ETag"), etag)
        r3, _ = self.req("/app.js", headers={"If-None-Match": etag})  # identity: another representation
        self.assertEqual(r3.status, 200)
        self.assertNotEqual(r3.getheader("ETag"), etag)
        r4, _ = self.req("/app.js", headers={"Accept-Encoding": "gzip;q=0"})
        self.assertIsNone(r4.getheader("Content-Encoding"))
        r5, data5 = self.req("/sub/logo.png", headers={"Accept-Encoding": "gzip"})
        self.assertEqual((r5.getheader("Content-Type"), r5.getheader("Content-Encoding")), ("image/png", None))
        self.assertEqual(data5, (self.root / "sub" / "logo.png").read_bytes())

    def test_head(self):
        r, data = self.req("/app.js", "HEAD")
        self.assertEqual((r.status, data), (200, b""))
        self.assertEqual(int(r.getheader("Content-Length")), (self.root / "app.js").stat().st_size)

    def test_deep_link_and_missing(self):
        r, data = self.req("/indexers/12?tab=x")
        self.assertEqual(r.status, 200)
        self.assertEqual(data, (self.root / "index.html").read_bytes())
        self.assertEqual(self.req("/missing.js")[0].status, 404)
        self.assertEqual(self.req("/sub/missing.png")[0].status, 404)

    def test_nothing_outside_the_root(self):
        for p in ("/.secret", "/escape.txt", "/../outside.txt", "/%2e%2e/outside.txt", "/sub/%2e%2e/%2e%2e/outside.txt",
                  "/..%2foutside.txt", "/sub%5c..%5c..%5coutside.txt"):
            r, data = self.req(p)
            self.assertNotIn(b"outside", data, p)
            self.assertNotEqual(data, b"no", p)

    def test_other_methods_on_gui_paths(self):
        c = http.client.HTTPConnection("127.0.0.1", self.srv.server_address[1], timeout=10)
        r, _ = self.req("/", "POST", body=b"x" * 5000, conn=c)
        self.assertEqual(r.status, 404)
        r, _ = self.req("/", conn=c)  # the same connection still answers: the body was read
        self.assertEqual(r.status, 200)
        c.close()
        self.assertEqual(Upstream.seen, [])

    # dredgr's routes.

    def test_routes_go_to_dredgr(self):
        for p in ("/dredgr/v1/system/status?x=1&y=%20", "/dredgr/v1", "/dredgr/v1/", "/ping", "/5/api?t=caps&apikey=k",
                  "/5/download?link=abc", "/api/v1/indexer/5/newznab?t=search", "/abc/api"):
            Upstream.seen.clear()
            r, data = self.req(p)
            self.assertEqual(r.status, 200, p)
            self.assertEqual(json.loads(data)["path"], p)
            self.assertEqual([s["path"] for s in Upstream.seen], [p])
        for p in ("/dredgr/v1x", "/dredgr", "/5/api/x", "/api"):
            Upstream.seen.clear()
            self.req(p)
            self.assertEqual(Upstream.seen, [], p)

    def test_request_relayed(self):
        port = self.srv.server_address[1]
        r, data = self.req("/dredgr/v1/indexers", "POST", body=b'{"a":1}',
                           headers={"X-Api-Key": "k", "Content-Type": "application/json", "Connection": "keep-alive, X-Mine",
                                    "X-Mine": "hop", "Accept-Encoding": "gzip"})
        s = Upstream.seen[0]
        self.assertEqual((s["method"], s["body"]), ("POST", b'{"a":1}'))
        self.assertEqual(s["headers"]["Host"], f"127.0.0.1:{port}")  # the browser's: dredgr's links point here
        self.assertEqual(s["headers"]["X-Api-Key"], "k")
        self.assertEqual(s["headers"]["Accept-Encoding"], "gzip")
        self.assertEqual(s["raw_headers"].count("host"), 1)
        self.assertNotIn("x-mine", s["raw_headers"])
        self.assertNotIn("connection", s["raw_headers"])
        for m in ("PUT", "PATCH", "DELETE", "HEAD"):
            Upstream.seen.clear()
            self.req("/dredgr/v1/tags/1", m, body=b"{}" if m in ("PUT", "PATCH") else None)
            self.assertEqual(Upstream.seen[0]["method"], m)

    def test_chunked_request_body(self):
        c = http.client.HTTPConnection("127.0.0.1", self.srv.server_address[1], timeout=10)
        c.request("POST", "/dredgr/v1/import", body=iter([b"PK\x03\x04", b"rest"]), encode_chunked=True,
                  headers={"Transfer-Encoding": "chunked"})
        self.assertEqual(c.getresponse().status, 200)
        c.close()
        s = Upstream.seen[0]
        self.assertEqual(s["body"], b"PK\x03\x04rest")
        self.assertNotIn("transfer-encoding", s["raw_headers"])

    def test_answer_relayed(self):
        r, data = self.req("/dredgr/v1/denied")
        self.assertEqual(r.status, 401)
        self.assertEqual(r.getheader("Content-Type"), "application/problem+json")
        self.assertEqual(r.getheader("X-Kept"), "kept")
        self.assertIsNone(r.getheader("X-Hop"))
        self.assertIsNone(r.getheader("Content-Security-Policy"))  # dredgr's answer, unchanged
        r, data = self.req("/dredgr/v1/x", "HEAD")
        self.assertEqual((r.status, data), (200, b""))

    def test_events_stream_unbuffered(self):
        Upstream.release.clear()
        c = http.client.HTTPConnection("127.0.0.1", self.srv.server_address[1], timeout=10)
        c.request("GET", "/dredgr/v1/stream", headers={"Accept": "text/event-stream"})
        r = c.getresponse()
        self.assertEqual(r.getheader("Content-Type"), "text/event-stream")
        first = b""
        while not first.endswith(b"\n\n"):
            first += r.read1(65536)  # arrives while dredgr still holds back the second event
        self.assertEqual(first, b"event: indexer\ndata: {\"id\":1}\n\n")
        Upstream.release.set()
        self.assertEqual(r.read(), b"event: end\ndata: {}\n\n")
        c.close()

    def test_dredgr_down_closes_without_an_answer(self):
        with self.assertRaises((http.client.RemoteDisconnected, ConnectionError)):
            self.req("/dredgr/v1/health", srv=self.down)
        self.assertEqual(self.req("/", srv=self.down)[0].status, 200)  # the GUI itself still loads

    def test_answer_cut_short_is_cut_short(self):
        with self.assertRaises(http.client.IncompleteRead):
            self.req("/dredgr/v1/short")

    def test_unix_socket_upstream(self):
        """A warm scenario's dredgr (U-27): through a unix socket, tools/gui/bridge.py's namespace half in
        front of it, relayed and streamed as over TCP; nothing behind the socket: closed, no answer."""
        import asyncio
        import bridge
        sock = self.tmp / "up.sock"
        loop = asyncio.new_event_loop()
        server = loop.run_until_complete(bridge.serve_ns(str(sock), *self.upstream))
        threading.Thread(target=loop.run_forever, daemon=True).start()
        srv = start(serve.make_server(("127.0.0.1", 0), str(sock), "", self.root, quiet=True))
        missing = start(serve.make_server(("127.0.0.1", 0), str(self.tmp / "none.sock"), "", self.root, quiet=True))
        try:
            r, data = self.req("/dredgr/v1/indexers?x=1", "POST", body=b'{"a":1}', srv=srv,
                               headers={"X-Api-Key": "k", "Content-Type": "application/json"})
            self.assertEqual(r.status, 200)
            self.assertEqual(json.loads(data)["path"], "/dredgr/v1/indexers?x=1")
            s = Upstream.seen[-1]
            self.assertEqual((s["method"], s["body"]), ("POST", b'{"a":1}'))
            self.assertEqual(s["headers"]["Host"], f"127.0.0.1:{srv.server_address[1]}")
            Upstream.release.clear()
            c = http.client.HTTPConnection("127.0.0.1", srv.server_address[1], timeout=10)
            c.request("GET", "/dredgr/v1/stream", headers={"Accept": "text/event-stream"})
            r = c.getresponse()
            first = b""
            while not first.endswith(b"\n\n"):
                first += r.read1(65536)
            self.assertEqual(first, b"event: indexer\ndata: {\"id\":1}\n\n")
            Upstream.release.set()
            self.assertEqual(r.read(), b"event: end\ndata: {}\n\n")
            c.close()
            with self.assertRaises((http.client.RemoteDisconnected, ConnectionError)):
                self.req("/dredgr/v1/health", srv=missing)
        finally:
            for x in (srv, missing):
                x.shutdown()
                x.server_close()
            server.close()
            loop.call_soon_threadsafe(loop.stop)

    def test_url_base(self):
        self.assertEqual(self.req("/", srv=self.based)[0].status, 404)
        self.assertEqual(self.req("/drx/", srv=self.based)[0].status, 404)
        self.assertEqual(self.req("/dredgr/v1/health", srv=self.based)[0].status, 404)
        self.assertEqual(Upstream.seen, [])
        for p in ("/dr/", "/dr/indexers"):
            r, data = self.req(p, srv=self.based)
            self.assertEqual(data, (self.root / "index.html").read_bytes(), p)
        # The bare base goes to {base}/, where the GUI's relative URLs resolve under the base.
        for p, to in (("/dr", "/dr/"), ("/dr?x=1", "/dr/?x=1")):
            r, data = self.req(p, srv=self.based)
            self.assertEqual((r.status, r.getheader("Location"), data), (308, to, b""), p)
        self.assertEqual(self.req("/dr", method="HEAD", srv=self.based)[0].status, 308)
        self.assertEqual(self.req("/dr", method="POST", srv=self.based)[0].status, 404)
        r, data = self.req("/dr/dredgr/v1/health?a=b", srv=self.based)
        self.assertEqual(json.loads(data)["path"], "/dr/dredgr/v1/health?a=b")  # dredgr strips its base itself
        self.req("/dr/5/download", srv=self.based)
        self.assertEqual(Upstream.seen[-1]["path"], "/dr/5/download")


if __name__ == "__main__":
    unittest.main(verbosity=1)
