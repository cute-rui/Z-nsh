"""Loopback tunnel fixture. Terminate TLS locally and never dial a client address."""
import socketserver
import ssl
import sys
from pathlib import Path

root = Path(sys.argv[1])
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(root / "server.pem", root / "server.key")


class Tunnel(socketserver.StreamRequestHandler):
    def handle(self):
        self.request.settimeout(10)
        first = self.rfile.read(1)
        if first == b"C":
            assert self.rfile.readline().startswith(b"ONNECT 127.0.0.1:17946 HTTP/")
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
            assert int.from_bytes(self.rfile.read(2), "big") == 17946
            self.wfile.write(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x46\x1a")
            route = "socks5"
        else:
            return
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
