#!/usr/bin/env bash
# Exercise a packaged GPUI payload against a synthetic protected handoff.
set -euo pipefail
app=$(realpath -e "${1:?Provide the installed application or AppImage}")
seed=$(realpath -e "${2:?Provide the native profile fixture executable}")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export HOME="$scratch/home" XDG_DATA_HOME="$scratch/data" XDG_RUNTIME_DIR="$scratch/run"
export XDG_CACHE_HOME="$scratch/cache" XDG_CONFIG_HOME="$scratch/config" TMPDIR="$scratch/tmp"
mkdir -m 700 "$HOME" "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR" "$TMPDIR"
unset WAYLAND_DISPLAY GNOME_KEYRING_CONTROL
drivers=(/usr/share/vulkan/icd.d/lvp_icd*.json)
[[ ${#drivers[@]} == 1 && -f ${drivers[0]} ]]
export VK_DRIVER_FILES="${drivers[0]}" APPIMAGE_EXTRACT_AND_RUN=1
xvfb-run -a dbus-run-session -- bash -euo pipefail -s -- "$app" "$seed" <<'TEST'
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
profile="$XDG_DATA_HOME/au.invid.desktop"
"$2" "$profile"
cp -- "$profile/handoff-v1.sealed" "$HOME/before"
setsid "$1" &
app_pid=$!
cleanup() {
    kill -- "-$app_pid" 2>/dev/null || true
    wait "$app_pid" 2>/dev/null || true
}
trap cleanup EXIT
window=$(timeout 45 xdotool search --sync --onlyvisible --name '^Invid$' | sed -n '1p')
for _ in {1..40}; do
    kill -0 "$app_pid"
    import -window "$window" "$HOME/desktop.png"
    if (( $(identify -format '%k' "$HOME/desktop.png") > 2 )); then
        cmp "$HOME/before" "$profile/native-profile-v1.sealed"
        cmp "$HOME/before" "$profile/handoff-v1.sealed"
        echo "The packaged desktop painted its native window and imported the protected handoff."
        exit 0
    fi
    sleep 0.25
done
echo 'The packaged desktop did not paint its window.' >&2
exit 1
TEST
