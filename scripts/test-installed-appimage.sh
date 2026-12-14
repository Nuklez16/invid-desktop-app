#!/usr/bin/env bash
# Run in a disposable Linux x64 guest. The old, unmodified app must authenticate
# both the HTTPS test endpoint and the 1.0.0 update with its own updater.
set -euo pipefail
if [[ $# != 2 || $EUID != 0 ]]; then
  echo 'Run as root with the released 0.7.0 AppImage and signed 1.0.0 AppImage' >&2
  exit 2
fi
old=$(realpath "$1")
new=$(realpath "$2")
echo "24b874e6669427df007c2bccc1421be22e08c96faaeae8624a84ea07fa5a2778  $old" | sha256sum -c -
cd "$(dirname "$0")/.."
# Build the locked verifier separately before entering the disposable guest.
test -x native/target/release/invid-update
native/target/release/invid-update appimage 1.0.0 "$new"
# The entire test filesystem, including all certificates, disappears on exit.
unshare --mount --net --pid --fork --mount-proc --propagation private bash -seu -- "$old" "$new" <<'GUEST'
set -o pipefail
ip link set lo up
mount -t tmpfs -o mode=1777,size=2G tmpfs /tmp
cd /tmp
umask 077
mkdir -m 755 fixtures
cd fixtures
printf '127.0.0.1 localhost updates.invid.au\n::1 localhost\n' >hosts
chmod 644 hosts
mount --bind "$PWD/hosts" /etc/hosts
openssl req -newkey rsa:2048 -nodes -x509 -days 1 -subj /CN=InvidTestRoot -keyout root.key -out root.pem 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=updates.invid.au -keyout tls.key -out tls.csr 2>/dev/null
printf 'subjectAltName=DNS:updates.invid.au\nextendedKeyUsage=serverAuth\n' >extensions
openssl x509 -req -in tls.csr -CA root.pem -CAkey root.key -CAcreateserial -days 1 -extfile extensions -out tls.crt
chmod 644 root.pem
mkdir -m 700 /tmp/profile
install -m 755 "$1" /tmp/profile/Invid.AppImage
chown -R nobody:"$(id -g nobody)" /tmp/profile
python3 - "$2" <<'SERVER' &
import http.server,json,pathlib,ssl,sys
package = pathlib.Path(sys.argv[1])
signature = pathlib.Path(str(package)+".sig").read_text().strip()
manifest = json.dumps({"version":"1.0.0","platforms":{"linux-x86_64-appimage":{
    "signature":signature,"url":"https://updates.invid.au/test.AppImage"}}}).encode()
class Update(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/linux-x64/latest.json":
            data = manifest
        elif path == "/test.AppImage":
            data = bytearray(package.read_bytes())
            if not pathlib.Path("retry").exists():
                data[-1] ^= 1
                path = "/corrupt"
        elif path == "/linux-x64/stable-v1.json":
            data = manifest
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type","application/octet-stream" if path.endswith("AppImage") else "application/json")
        self.send_header("Content-Length",str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        pathlib.Path(path.rsplit("/",1)[1]+".served").touch()
        print("Served",path,flush=True)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain("tls.crt","tls.key")
server = http.server.ThreadingHTTPServer(("127.0.0.1",443),Update)
server.socket = ctx.wrap_socket(server.socket,server_side=True)
pathlib.Path("ready").touch()
server.serve_forever()
SERVER
for i in {1..100}; do [[ -e ready ]] && break; sleep 0.1; done
test -e ready
cat >desktop.sh <<'DESKTOP'
set -eu
./Invid.AppImage &
app=$!
# Keep X and the session bus alive across the Tauri restart.
for i in {1..120}; do
  if [[ -e /tmp/fixtures/retry ]]; then
    kill -0 "$app"
    window=$(xdotool search --onlyvisible --name "Invid" | head -1)
    xdotool windowfocus --sync "$window"
    # The pinned 0.7.0 retry control at the fixed Xvfb geometry.
    xdotool mousemove --window "$window" 640 500 click 1
    break
  fi
  sleep .5
done
sleep 75
DESKTOP
chmod 644 desktop.sh
launch() {
  (cd /tmp/profile && exec setpriv --reuid=nobody --regid="$(id -g nobody)" --clear-groups env -i \
    PATH=/usr/bin:/bin USER=nobody HOME=/tmp/profile TMPDIR=/tmp LANG=C.UTF-8 \
    SSL_CERT_FILE=/tmp/fixtures/root.pem APPIMAGE_EXTRACT_AND_RUN=1 \
    xvfb-run -a -s "-screen 0 1280x1024x24" dbus-run-session -- bash /tmp/fixtures/desktop.sh) >app.log 2>&1 &
}
launch
for i in {1..100}; do [[ -e corrupt.served ]] && break; sleep .2; done
test -f corrupt.served
sleep 3
cmp "$1" /tmp/profile/Invid.AppImage
test ! -e stable-v1.json.served
echo 'Tampered AppImage left the original installation intact'
touch retry
for i in {1..120}; do
  if [[ -f stable-v1.json.served ]]; then
    test -f latest.json.served && test -f test.AppImage.served || exit 1
    cmp "$2" /tmp/profile/Invid.AppImage
    test -x /tmp/profile/Invid.AppImage
    echo 'Signed 0.7.0 to 1.0.0 AppImage upgrade and restart passed'
    exit 0
  fi
  sleep 0.5
done
echo 'Timed out waiting for the restarted bridge' >&2
tail -12 app.log >&2
exit 1
GUEST
