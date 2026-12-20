"""Disposable OAuth metadata and token endpoints for the isolated CI keyring."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs
import base64
import hashlib
import json
import os
import subprocess
import threading


class Provider(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def reply(self, payload, code=200):
        data = json.dumps(payload).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        assert self.path == "/.well-known/oauth-authorization-server"
        self.reply(dict(issuer=issuer, token_endpoint=issuer+"/token",
                        device_authorization_endpoint=issuer+"/device",
                        authorization_endpoint=issuer+"/auth"))

    def do_POST(self):
        params = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        assert params["client_id"] == ["fixture"]
        assert "client_secret" not in params
        if self.path == "/device":
            self.reply(dict(device_code="private-code", user_code="SHOW-ME",
                            verification_uri=issuer+"/verify", expires_in=30, interval=1))
            return
        assert self.path == "/token"
        grant, = params["grant_type"]
        if grant == "authorization_code":
            verifier, = params["code_verifier"]
            digest = hashlib.sha256(verifier.encode()).digest()
            assert params["code"][0] == base64.urlsafe_b64encode(digest).decode().rstrip("=")
            assert params["redirect_uri"][0].startswith("http://127.0.0.1:")
        elif grant == "urn:ietf:params:oauth:grant-type:device_code":
            assert params["device_code"] == ["private-code"]
            if not self.server.pending:
                self.server.pending = True
                self.reply(dict(error="authorization_pending"), 400)
                return
        elif grant == "refresh_token":
            assert params["refresh_token"] == ["private-renew"]
            self.reply(dict(token_type="Bearer", access_token="renewed-access",
                            refresh_token="rotated-renew", expires_in=120))
            return
        else:
            self.send_error(400)
            return
        self.reply(dict(token_type="Bearer", access_token="first-access",
                        refresh_token="private-renew", expires_in=1))


with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
    issuer = "http://127.0.0.1:" + str(server.server_port)
    server.pending = False
    threading.Thread(target=server.serve_forever, daemon=True).start()
    subprocess.run(["cargo", "test", "--locked", "-p", "nx-sync",
                    "credential_service_round_trip", "--", "--ignored"],
                   env=dict(os.environ, NX_OAUTH_FIXTURE=issuer), check=True)
    server.shutdown()
