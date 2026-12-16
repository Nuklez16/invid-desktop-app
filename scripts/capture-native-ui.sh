#!/usr/bin/env bash
# Capture preview states of the native UI on a virtual display with the
# software Vulkan driver, into native/target/preview/<state>-<W>x<H>.png.
#
#   scripts/capture-native-ui.sh [WIDTHxHEIGHT] [state...]
#
# With no states it captures all of them; 1440x900 matches the 1.0.0
# reference images in docs/native/reference.
set -euo pipefail
cd "$(dirname "$0")/../native"
size=${1:-1440x900}
shift || true
[[ $size =~ ^[0-9]+x[0-9]+$ ]] || { echo "size must be WIDTHxHEIGHT" >&2; exit 2; }
# PREVIEW_APP names an already built preview (a copy, when the target
# folder is shared and another build may replace it meanwhile).
if [[ -n ${PREVIEW_APP:-} ]]; then
  app=$PREVIEW_APP
else
  cargo build --locked -p invid-shell --example preview
  app=${CARGO_TARGET_DIR:-target}/debug/examples/preview
fi
if (( $# == 0 )); then
  mapfile -t states < <("$app" 2>&1 | awk '/^  [a-z]/ { print $1 }')
  set -- "${states[@]}"
fi
mkdir -p target/preview
unset WAYLAND_DISPLAY
# The fixtures' "Today at 7:01 AM" are UTC times.
export TZ=UTC
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
width=${size%x*} height=${size#*x}
xvfb-run -a -s "-screen 0 $((width + 64))x$((height + 64))x24" bash -eu -o pipefail -s "$app" "$size" "$@" <<'CAPTURE'
app=$1 size=$2
shift 2
for state in "$@"; do
  "$app" "$state" "$size" &
  pid=$!
  id=$(timeout 60 xdotool search --all --sync --onlyvisible --pid "$pid" --name "^Invid preview: $state\$" | head -1)
  # Keep the pointer off the window so nothing shows its hover state.
  xdotool mousemove --window "$id" 1 1 mousemove $((${size%x*} + 32)) $((${size#*x} + 32))
  # Unless the state's reference had it over something.
  pointer=$("$app" --pointer "$state" 2>/dev/null || true)
  if [[ -n $pointer ]]; then
    xdotool mousemove --window "$id" $pointer
  fi
  out="target/preview/$state-$size.png" previous=$(mktemp --suffix=.png) painted=0
  # Wait for two identical, non-blank paints in a row.
  for _ in {1..120}; do
    sleep 0.25
    import -window "$id" "$out"
    if (( $(identify -format '%k' "$out") > 2 )); then
      if (( painted )) && compare -metric AE "$previous" "$out" null: 2>/dev/null; then
        break
      fi
      cp "$out" "$previous"
      painted=1
    fi
  done
  rm -f "$previous"
  kill "$pid"
  wait "$pid" 2>/dev/null || true
  echo "$out"
done
CAPTURE
