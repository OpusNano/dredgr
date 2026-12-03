"""The only way into a GUI namespace (docs/GUI.md, G0d, U-5): a byte-for-byte TCP relay in two
halves that meet at a unix socket on the shared filesystem: the GUI's warm instances
(tools/gui/warm.py) and a preview of the GUI on a LAN are reached through it. A filesystem unix
socket belongs to no network namespace, so it crosses from the host into the namespace without
giving the namespace any network route: nothing inside can open a connection out through it, it
can only answer one.

    # inside the namespace (refuses elsewhere): the socket to dredgr on its loopback
    RIG_NS=preview rig/in.sh python3 -I tools/gui/bridge.py ns --socket .rig/gui/preview.sock --to 127.0.0.1:9696
    # on the host: an address of the host to the socket; only private-network peers are served
    python3 -I tools/gui/bridge.py host --listen <address>:9797 --socket .rig/gui/preview.sock

Each accepted connection gets one connection on the other side and the bytes are copied both ways
unchanged (a server-sent event passes at once); a clean end of one direction is passed on as a
half-close, a reset or error closes both. The socket is the owner's only (0600): another local
user cannot reach the namespace through it. At most MAX_CONNS connections at once; more are
closed at once. Python standard library only; tests: tools/gui/bridge_test.py.
"""

import argparse
import asyncio
import ipaddress
import os
import pathlib
import stat
import sys

MAX_CONNS = 64
CHUNK = 64 * 1024


def peer_allowed(host):
    """A peer the host half serves: loopback, private, link-local (IPv4-mapped unwrapped). The
    preview is for a LAN; a router forwarding the port from the internet is refused."""
    try:
        ip = ipaddress.ip_address(host.split("%", 1)[0])
    except ValueError:
        return False
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped:
        ip = ip.ipv4_mapped
    return ip.is_loopback or ip.is_private or ip.is_link_local


async def _pump(reader, writer):
    """Copy until the end; True on a clean end (passed on as a half-close), False on an error."""
    try:
        while data := await reader.read(CHUNK):
            writer.write(data)
            await writer.drain()
        if writer.can_write_eof():
            writer.write_eof()
        return True
    except (ConnectionError, OSError):
        return False


async def splice(r1, w1, r2, w2):
    """Both directions until both ended cleanly or one failed; then both closed."""
    a = asyncio.ensure_future(_pump(r1, w2))
    b = asyncio.ensure_future(_pump(r2, w1))
    pending = {a, b}
    try:
        while pending:
            done, pending = await asyncio.wait(pending, return_when=asyncio.FIRST_COMPLETED)
            if not all(t.result() for t in done):
                break
    finally:
        for t in pending:
            t.cancel()
        for w in (w1, w2):
            w.close()
        for w in (w1, w2):
            try:
                await w.wait_closed()
            except (ConnectionError, OSError):
                pass


class Relay:
    """Accepts on one side, connects with `connect()` on the other, splices the two."""

    def __init__(self, connect, allow=None):
        self.connect, self.allow, self.open = connect, allow, 0

    async def handle(self, reader, writer):
        if self.open >= MAX_CONNS or (self.allow and not self.allow(writer)):
            writer.close()
            return
        self.open += 1
        try:
            try:
                r2, w2 = await self.connect()
            except OSError:
                writer.close()  # nothing behind: the client sees the connection closed, no answer
                return
            await splice(reader, writer, r2, w2)
        finally:
            self.open -= 1


def _peer_ok(writer):
    peer = writer.get_extra_info("peername")
    return bool(peer) and peer_allowed(peer[0])


async def serve_ns(sock_path, to_host, to_port):
    """Namespace half: the unix socket (0600, a stale one replaced) to loopback TCP."""
    p = pathlib.Path(sock_path)
    if p.is_socket():
        p.unlink()
    elif p.exists():
        raise SystemExit(f"bridge: {p} exists and is not a socket")
    relay = Relay(lambda: asyncio.open_connection(to_host, to_port))
    old = os.umask(0o177)
    try:
        server = await asyncio.start_unix_server(relay.handle, path=str(p))
    finally:
        os.umask(old)
    os.chmod(p, stat.S_IRUSR | stat.S_IWUSR)
    return server


async def serve_host(listen_host, listen_port, sock_path):
    """Host half: TCP on the LAN address to the unix socket, private-network peers only."""
    relay = Relay(lambda: asyncio.open_unix_connection(str(sock_path)), allow=_peer_ok)
    return await asyncio.start_server(relay.handle, listen_host, listen_port, reuse_address=True)


def host_port(s, what):
    host, sep, port = s.rpartition(":")
    if not sep or not port.isdigit():
        raise SystemExit(f"bridge: {what} must be host:port, not {s!r}")
    return host.strip("[]"), int(port)


async def _run(server, banner):
    print(banner, flush=True)
    async with server:
        await server.serve_forever()


def main():
    ap = argparse.ArgumentParser(description="The preview's relay (docs/GUI.md, G0d).")
    sub = ap.add_subparsers(dest="mode", required=True)
    ns = sub.add_parser("ns", help="inside the namespace: the unix socket to loopback TCP")
    ns.add_argument("--socket", required=True)
    ns.add_argument("--to", default="127.0.0.1:9696")
    host = sub.add_parser("host", help="on the host: LAN TCP to the unix socket")
    host.add_argument("--listen", required=True)
    host.add_argument("--socket", required=True)
    a = ap.parse_args()
    contained = os.environ.get("DREDGR_CONTAINED") == "1"
    if a.mode == "ns":
        if not contained:
            sys.exit("bridge: refusing: the ns half runs inside a rig namespace (RIG_NS=preview rig/in.sh ...)")
        th, tp = host_port(a.to, "--to")
        if not ipaddress.ip_address(th).is_loopback:
            sys.exit("bridge: --to must be a loopback address")
        coro = serve_ns(a.socket, th, tp)
        banner = f"bridge: {a.socket} -> {th}:{tp} (namespace)"
    else:
        if contained:
            sys.exit("bridge: refusing: the host half runs on the host, not in a namespace")
        lh, lp = host_port(a.listen, "--listen")
        coro = serve_host(lh, lp, a.socket)
        banner = f"bridge: {lh}:{lp} -> {a.socket} (host, private peers only)"

    async def go():
        await _run(await coro, banner)
    try:
        asyncio.run(go())
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
