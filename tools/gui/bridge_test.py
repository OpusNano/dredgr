"""Tests of the preview's relay (tools/gui/bridge.py, G0d, U-5), in-process: both halves on loopback
and a unix socket in a temporary folder, a fake upstream behind them. Run by tools/gui/check.sh:

    python3 -I tools/gui/bridge_test.py
"""

import asyncio
import os
import pathlib
import socket
import stat
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True  # no __pycache__ in tools/gui/: the loop needs a clean checkout
HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bridge  # noqa: E402

T = 5  # seconds any single wait may take


class Relay(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.sock = pathlib.Path(self.tmp.name) / "p.sock"
        self.upstream_conns = []
        self.release = asyncio.Event()
        self.mode = "echo"

        async def upstream(reader, writer):
            self.upstream_conns.append((reader, writer))
            if self.mode == "echo":  # echo until the client's end, then end too
                while data := await reader.read(65536):
                    writer.write(data)
                    await writer.drain()
                writer.close()
            elif self.mode == "stream":  # one piece, the next only once released
                writer.write(b"first\n")
                await writer.drain()
                await self.release.wait()
                writer.write(b"second\n")
                await writer.drain()
                writer.close()
            else:  # "hold": read until the end, report it
                while await reader.read(65536):
                    pass
                self.upstream_ended.set()
                writer.close()

        self.upstream_ended = asyncio.Event()
        self.up = await asyncio.start_server(upstream, "127.0.0.1", 0)
        up_port = self.up.sockets[0].getsockname()[1]
        self.ns = await bridge.serve_ns(self.sock, "127.0.0.1", up_port)
        self.host = await bridge.serve_host("127.0.0.1", 0, self.sock)
        self.port = self.host.sockets[0].getsockname()[1]

    async def asyncTearDown(self):
        for s in (self.host, self.ns, self.up):
            s.close()
        self.tmp.cleanup()

    async def client(self):
        return await asyncio.wait_for(asyncio.open_connection("127.0.0.1", self.port), T)

    async def test_bytes_both_ways_and_half_close(self):
        payload = os.urandom(3 * 1024 * 1024 + 7)
        r, w = await self.client()
        w.write(payload)
        w.write_eof()  # half-close: the answer must still come back whole
        got = await asyncio.wait_for(r.read(), T)
        self.assertEqual(got, payload)
        w.close()

    async def test_streams_without_buffering(self):
        self.mode = "stream"
        r, w = await self.client()
        self.assertEqual(await asyncio.wait_for(r.readline(), T), b"first\n")  # before the upstream ends
        self.release.set()
        self.assertEqual(await asyncio.wait_for(r.readline(), T), b"second\n")
        self.assertEqual(await asyncio.wait_for(r.read(), T), b"")
        w.close()

    async def test_reset_closes_the_other_side(self):
        self.mode = "hold"
        r, w = await self.client()
        w.write(b"GET / HTTP/1.1\r\n\r\n")
        await w.drain()
        for _ in range(100):
            if self.upstream_conns:
                break
            await asyncio.sleep(0.01)
        s = w.get_extra_info("socket")
        s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b"\x01\x00\x00\x00\x00\x00\x00\x00")
        w.transport.abort()  # a reset, not a clean end
        await asyncio.wait_for(self.upstream_ended.wait(), T)

    async def test_nothing_behind_closes_without_answer(self):
        self.up.close()
        await self.up.wait_closed()
        r, w = await self.client()
        self.assertEqual(await asyncio.wait_for(r.read(), T), b"")
        w.close()
        self.ns.close()
        await self.ns.wait_closed()
        self.sock.unlink(missing_ok=True)
        r, w = await self.client()
        self.assertEqual(await asyncio.wait_for(r.read(), T), b"")
        w.close()

    async def test_connection_limit(self):
        self.mode = "hold"
        old = bridge.MAX_CONNS
        bridge.MAX_CONNS = 2
        try:
            held = [await self.client() for _ in range(2)]
            for _, w in held:
                w.write(b"x")
                await w.drain()
            for _ in range(100):
                if len(self.upstream_conns) == 2:
                    break
                await asyncio.sleep(0.01)
            r, w = await self.client()
            self.assertEqual(await asyncio.wait_for(r.read(), T), b"")  # the third: closed at once
            self.assertEqual(len(self.upstream_conns), 2)
            for _, hw in held:
                hw.close()
            w.close()
        finally:
            bridge.MAX_CONNS = old

    async def test_refused_peer_is_closed(self):
        relay_srv = await asyncio.start_server(
            bridge.Relay(lambda: asyncio.open_unix_connection(str(self.sock)), allow=lambda w: False).handle,
            "127.0.0.1", 0)
        try:
            r, w = await asyncio.open_connection("127.0.0.1", relay_srv.sockets[0].getsockname()[1])
            self.assertEqual(await asyncio.wait_for(r.read(), T), b"")
            self.assertEqual(self.upstream_conns, [])
            w.close()
        finally:
            relay_srv.close()

    async def test_socket_is_the_owners_only(self):
        self.assertTrue(self.sock.is_socket())
        self.assertEqual(stat.S_IMODE(self.sock.stat().st_mode), 0o600)

    async def test_stale_socket_replaced_other_file_refused(self):
        self.ns.close()
        await self.ns.wait_closed()  # a clean close removes the file; a killed bridge leaves it:
        stale = socket.socket(socket.AF_UNIX)
        stale.bind(str(self.sock))
        stale.close()
        self.assertTrue(self.sock.is_socket())
        self.ns = await bridge.serve_ns(self.sock, "127.0.0.1", self.up.sockets[0].getsockname()[1])
        r, w = await self.client()
        w.write(b"ping")
        w.write_eof()
        self.assertEqual(await asyncio.wait_for(r.read(), T), b"ping")
        w.close()
        plain = pathlib.Path(self.tmp.name) / "plain"
        plain.write_text("not a socket")
        with self.assertRaises(SystemExit):
            await bridge.serve_ns(plain, "127.0.0.1", 1)
        self.assertEqual(plain.read_text(), "not a socket")


class Peers(unittest.TestCase):
    def test_private_networks_only(self):
        for ok in ("127.0.0.1", "192.168.7.20", "10.1.2.3", "172.16.0.9", "169.254.1.1", "::1",
                   "fe80::1%eth0", "fd00::5", "::ffff:192.168.1.2"):
            self.assertTrue(bridge.peer_allowed(ok), ok)
        for bad in ("8.8.8.8", "93.184.216.34", "2a00:1450::1", "::ffff:8.8.8.8", "", "x"):
            self.assertFalse(bridge.peer_allowed(bad), bad)


class Refusals(unittest.TestCase):
    def run_main(self, args, contained):
        env = {k: v for k, v in os.environ.items() if k != "DREDGR_CONTAINED"}
        if contained:
            env["DREDGR_CONTAINED"] = "1"
        return subprocess.run([sys.executable, "-I", "-B", str(HERE / "bridge.py"), *args], env=env,
                              capture_output=True, text=True, timeout=30)

    def test_each_half_in_its_place(self):
        with tempfile.TemporaryDirectory() as d:
            s = str(pathlib.Path(d) / "s.sock")
            r = self.run_main(["ns", "--socket", s], contained=False)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("refusing", r.stderr)
            r = self.run_main(["host", "--listen", "127.0.0.1:0", "--socket", s], contained=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("refusing", r.stderr)
            r = self.run_main(["ns", "--socket", s, "--to", "192.168.7.1:80"], contained=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("loopback", r.stderr)
            self.assertFalse(pathlib.Path(s).exists())


if __name__ == "__main__":
    unittest.main(verbosity=1)
