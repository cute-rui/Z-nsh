"""Loopback tunnel fixture. Terminate TLS locally and never dial a client address."""
import select
import socket
import socketserver
import ssl
import sys
from pathlib import Path

root = Path(sys.argv[1])
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(root / "server.pem", root / "server.key")


class Tunnel(socketserver.StreamRequestHandler):

    def relay(self, route, port):
        # Restrict forwarding to the file servers created by verify-file-delivery.
        assert port in (17943, 17944) or port in range(17951, 17961)
        with socket.create_connection(("127.0.0.1", port), timeout=10) as backend:
            kind = {17943: "sftp", 17944: "ftps"}.get(port, "passive")
            with (root / f"{route}-{kind}").open("ab") as log:
                log.write(b"+")
            sockets = (self.request, backend)
            while True:
                ready, _, _ = select.select(sockets, [], [], 15)
                if not ready:
                    return
                for source in ready:
                    data = source.recv(65536)
                    if not data:
                        return
                    (backend if source is self.request else self.request).sendall(data)

    def handle(self):
        self.request.settimeout(10)
        first = self.rfile.read(1)
        if first == b"C":
            verb, server, version = self.rfile.readline().split()
            assert verb == b"ONNECT" and server.startswith(b"127.0.0.1:") and version.startswith(b"HTTP/")
            port = int(server.split(b":")[1])
            while (line := self.rfile.readline()) not in (b"", b"\r\n"):
                assert b"secret" not in line
            self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
            route = "http"
        elif first == b"\x05":
            count = self.rfile.read(1)[0]
            assert 0 in self.rfile.read(count)
            self.wfile.write(b"\x05\x00")
            assert self.rfile.read(3) == b"\x05\x01\x00"
            address_type = self.rfile.read(1)
            if address_type == b"\x01":
                assert self.rfile.read(4) == b"\x7f\x00\x00\x01"
            else:
                assert address_type == b"\x03"
                assert self.rfile.read(self.rfile.read(1)[0]) == b"127.0.0.1"
            port = int.from_bytes(self.rfile.read(2), "big")
            self.wfile.write(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x46\x1a")
            route = "socks5"
        else:
            return
        if port != 17946:
            return self.relay(route, port)
        try:
            with tls.wrap_socket(self.request, server_side=True) as secure:
                with secure.makefile("rb") as stream:
                    method, path, version = stream.readline().split()
                    assert method == b"PUT" and version == b"HTTP/1.1"
                    assert path in (b"/shot", b"https://127.0.0.1:17946/shot")
                    headers = {}
                    while (line := stream.readline()) not in (b"", b"\r\n"):
                        key, value = line.split(b":", 1)
                        headers[key.lower()] = value.strip()
                    assert headers[b"authorization"] == b"Bearer test-secret"
                    data = stream.read(int(headers[b"content-length"]))
                    (root / (route + ".nef")).write_bytes(data)
                    secure.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        except ssl.SSLError:
            # The extra negative case rejects a trusted leaf with the wrong pin.
            (root / "rejected").touch()


with socketserver.ThreadingTCPServer(("127.0.0.1", 17945), Tunnel) as server:
    server.serve_forever()
