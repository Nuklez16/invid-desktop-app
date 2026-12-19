#!/usr/bin/env bash
# Only run on disposable Actions guests. A separate display, bus and keyring
# belong to the test account. TLS traffic never leaves the guest.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# Resolve inputs without touching the host, also exercised by CI regression tests.
if [[ ${1:-} == --plan ]]; then
    shift
    case ${1:-} in deb|appimage|rpm) ;; *) exit 2 ;; esac
    exec python3 "$here/rehearsal.py" "$1" "${2:-1.0.0}"
fi
[[ $EUID == 0 && ${RUNNER_ENVIRONMENT:-} == github-hosted &&
   ${GITHUB_REPOSITORY:-} == Nuklez16/invid-desktop-app ]]
case ${GITHUB_REF:-} in
    refs/heads/master|refs/heads/develop|refs/heads/release-sequence-1.2.8-1.2.9) ;;
    *) exit 1 ;;
esac
kind=$1
# The release the desktop is on when it meets the candidate. PREVIOUS is reached
# as its users reached it: 1.0.0 updates itself to the published package.
from=${2:-1.0.0}
case "$kind" in
    deb|appimage|rpm) ;;
    *) exit 2 ;;
esac
metadata=$(python3 "$here/rehearsal.py" "$kind" "$from" --lines)
mapfile -t release <<< "$metadata"
version=${release[0]}
previous_version=${release[1]}
previous_name=${release[2]}
previous_url=${release[3]}
payload=$(realpath candidate)
root=$(mktemp -d)
chmod 755 "$root"
cp "$here/fixture.py" "$root/"
cd "$root"
bridge=$(python3 -c 'from fixture import PACKAGES; import sys; print(PACKAGES[sys.argv[1]][0].format("1.0.0"))' "$kind")
curl --fail --location --silent --show-error --retry 3 --max-time 180 \
    "https://github.com/Nuklez16/invid-desktop-app/releases/download/v1.0.0/$bridge" -o "$bridge"
python3 - "$kind" "$bridge" <<'PY'
from fixture import PACKAGES, Path, digest, sys
if digest(Path(sys.argv[2])) != PACKAGES[sys.argv[1]][3]:
    raise SystemExit("Bridge digest mismatch")
PY
previous=()
if [[ $from == "$previous_version" ]]; then
    mkdir previous
    for part in "" .sig .sha256; do
        curl --fail --location --silent --show-error --retry 3 --max-time 180 \
            "$previous_url$part" -o "previous/$previous_name$part"
    done
    previous=("$root/previous")
fi
useradd -m -s /bin/bash upgrade
binary=/usr/bin/invid-desktop-app
case "$kind" in
    deb) apt-get -y install "./$bridge" ;;
    rpm) dnf -y install "./$bridge" ;;
    appimage)
        binary=/home/upgrade/Invid.AppImage
        install -m755 -o upgrade -g upgrade "$bridge" "$binary" ;;
esac
# Allow exactly the requested package manager through sudo on this guest.
# The bridge tries a graphical privilege prompt first. Map that prompt to
# unattended authorization for the real package transaction in this VM.
if [[ $kind != appimage ]]; then
    manager=dpkg
    [[ $kind != rpm ]] || manager=rpm
    printf 'upgrade ALL=(root) NOPASSWD: %s\n' "$(command -v "$manager")" >/etc/sudoers.d/invid-test
    chmod 440 /etc/sudoers.d/invid-test
    mkdir bin
    printf '#!/bin/sh\nexec sudo -n "$@"\n' >bin/pkexec
    chmod 755 bin/pkexec
    # 1.1.0 and later only run the system's own pkexec, by its full path.
    install -m755 bin/pkexec /usr/bin/pkexec
fi
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=InvidFixture -keyout ca.key -out ca.pem 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=updates.invid.au -keyout leaf.key -out leaf.csr 2>/dev/null
printf 'subjectAltName=DNS:updates.invid.au\nextendedKeyUsage=serverAuth\n' > extensions
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 1 -extfile extensions -out leaf.pem
unlink ca.key
if [[ $kind == rpm ]]; then
    cp ca.pem /etc/pki/ca-trust/source/anchors/invid.crt
    update-ca-trust
else
    cp ca.pem /usr/local/share/ca-certificates/invid.crt
    update-ca-certificates
fi
printf '127.0.0.1 updates.invid.au\n' >> /etc/hosts
[[ $(getent ahostsv4 updates.invid.au | awk '{print $1}' | sort -u) == 127.0.0.1 ]]
python3 fixture.py "$payload" "$kind" "${previous[@]}" &
server=$!
trap 'kill "$server" 2>/dev/null || true' EXIT
for _ in {1..100}; do [[ -e ready ]] && break; sleep .1; done
test -e ready
# The worker enables the valid response only after seeing the corrupt download.
mkdir markers
chown upgrade markers
for name in retry first-retry advance; do ln -s "markers/$name" "$name"; done
runuser -u upgrade -- env HOME=/home/upgrade PATH="$root/bin:$PATH" NO_PROXY=updates.invid.au \
    XDG_RUNTIME_DIR=/home/upgrade/run XDG_DATA_HOME=/home/upgrade/data \
    APPIMAGE_EXTRACT_AND_RUN=1 WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 \
    bash -ec 'mkdir -m700 "$XDG_RUNTIME_DIR"; exec xvfb-run -a dbus-run-session -- bash -euo pipefail -s -- "$@"' bash "$binary" "$root" "$from" "$previous_version" <<'TEST'
cd "$HOME"
# Exercise the group-writable directory produced by the bridge with this umask.
umask 002
app=$1
work=$2
from=$3
previous_version=$4
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --foreground --unlock --components=secrets >/dev/null &
keyring=$!
gdbus wait --session --timeout 15 org.freedesktop.secrets
wait_marker() {
    for _ in {1..180}; do
        [[ -e "$work/$1" ]] && return
        sleep .5
    done
    echo "No $1 marker" >&2
    exit 1
}
profile="$XDG_DATA_HOME/au.invid.desktop"
window() { timeout 45 xdotool search --onlyvisible --sync --name '^Invid$' | head -n1; }
if [[ $from == "$previous_version" ]]; then
    touch "$work/markers/first-retry"
    setsid "$app" &
    wait_marker first-valid
    wait_marker first-restarted
    pid=$(xdotool getwindowpid "$(window)")
    cmp "$profile/handoff-v1.sealed" "$profile/native-profile-v1.sealed"
    identity=$(sha256sum "$profile/native-profile-v1.sealed")
    kill "$pid"
    for _ in {1..60}; do kill -0 "$pid" 2>/dev/null || break; sleep .5; done
    if kill -0 "$pid" 2>/dev/null; then echo "$previous_version did not stop" >&2; exit 1; fi
    touch "$work/markers/advance"
fi
before=$(sha256sum "$app")
setsid "$app" &
old=$!
wait_marker corrupt
sleep 4
kill -0 "$old"
[[ $(sha256sum "$app") == "$before" ]]
[[ $from == "$previous_version" || ! -e "$profile/handoff-v1.sealed" ]]
kill -- "-$old"
wait "$old" || true
if [[ $from == 1.0.0 ]]; then
    mkdir -p "$profile"
    chmod 775 "$profile"
fi
touch "$work/markers/retry"
setsid "$app" &
wait_marker valid
wait_marker restarted
[[ $(sha256sum "$app") != "$before" ]]
[[ $(stat -c %a "$profile") == 755 ]]
cmp "$profile/handoff-v1.sealed" "$profile/native-profile-v1.sealed"
[[ $from != "$previous_version" || $(sha256sum "$profile/native-profile-v1.sealed") == "$identity" ]]
[[ -n $(window) ]]
kill -0 "$keyring"
echo "Invid $from refused tampering and reopened the native profile after upgrade."
TEST
case "$kind" in
    deb) [[ $(dpkg-query -W -f='${Version}' invid-desktop) == "$version" ]] ;;
    rpm) [[ $(rpm -q --qf '%{VERSION}' invid-desktop) == "$version" ]] ;;
    appimage) cmp "$binary" "$payload/Invid.Desktop_${version}_amd64.AppImage" ;;
esac
