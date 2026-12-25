#!/usr/bin/env bash
# Isolated fixtures inside one PR runner. No personal endpoints or accounts.
set -euo pipefail
work=$(mktemp -d "$RUNNER_TEMP/znsh-delivery-XXXXXX")
mkdir "$work/sftp" "$work/ftps"
python3 -m venv "$work/py"
"$work/py/bin/pip" install --disable-pip-version-check --quiet pyftpdlib==2.1.0 pyOpenSSL
ssh-keygen -q -t ed25519 -N '' -f "$work/ssh"
export NX_SFTP_PIN
NX_SFTP_PIN=$(ssh-keygen -lf "$work/ssh.pub" -E sha256 | awk '{ print $2 }')
openssl req -x509 -nodes -newkey rsa:2048 -days 1 -subj /CN=fixture-ca \
  -addext 'basicConstraints=critical,CA:TRUE' -keyout "$work/ca.key" -out "$work/ca.pem" 2>/dev/null
openssl x509 -in "$work/ca.pem" -outform der -out "$work/ca.der"
openssl req -nodes -newkey rsa:2048 -subj /CN=127.0.0.1 -out "$work/server.csr" -keyout "$work/server.key" 2>/dev/null
printf 'subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' >"$work/ext"
openssl x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" \
  -CAcreateserial -days 1 -extfile "$work/ext" -out "$work/server.pem"
"$1" serve sftp "$work/sftp" --addr 127.0.0.1:17943 --user fixture --pass fixture-secret \
    --key "$work/ssh" > "$work/sftp.log" 2>&1 &
sftp=$!
"$work/py/bin/python" - "$work" <<'PY' > "$work/ftps.log" 2>&1 &
import sys
from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import TLS_FTPHandler
from pyftpdlib.servers import FTPServer
folder = sys.argv[1]
auth = DummyAuthorizer()
auth.add_user("fixture","fixture-secret",folder+"/ftps",perm="elradfmwMT")
TLS_FTPHandler.authorizer = auth
TLS_FTPHandler.passive_ports = range(17951, 17961)
TLS_FTPHandler.certfile = folder+"/server.pem"
TLS_FTPHandler.keyfile = folder+"/server.key"
TLS_FTPHandler.tls_control_required = True
TLS_FTPHandler.tls_data_required = True
FTPServer(("127.0.0.1",17944), TLS_FTPHandler).serve_forever()
PY
ftps=$!
openssl x509 -in "$work/server.pem" -outform der -out "$work/server.der"
python3 .github/scripts/upload-proxy.py "$work" > "$work/proxy.log" 2>&1 &
proxy=$!
trap 'kill "$sftp" "$ftps" "$proxy" 2>/dev/null || true' EXIT
trap 'tail -n 30 "$work/"*.log' ERR
for port in 17943 17944 17945; do
    timeout 15 bash -c 'until echo > "/dev/tcp/127.0.0.1/$1" 2>/dev/null; do sleep 0.3; done' _ "$port"
done
NX_FTPS_CA="$work/ca.der" NX_UPLOAD_SERVICES="$work" \
    cargo test --locked -p nx-sync real_file_delivery -- --ignored --nocapture
bash .github/scripts/verify-releases.sh "$work/py/bin/python"
