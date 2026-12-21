#!/usr/bin/env bash
# Capture preview states of the native UI on a virtual display with the
# software Vulkan driver, into native/target/preview/<state>-<W>x<H>.png.
#
#   scripts/capture-native-ui.sh [WIDTHxHEIGHT] [state...]
#
# With no states it captures all of them; 1440x900 matches the 1.0.0
# reference images in docs/native/reference. With PREVIEW_PACKAGE=invid-setup
# it captures setup's window instead, each state at its own size unless one
# is given (640x700 matches 1.0.0's setup, 1280x800 the update card).
set -euo pipefail
cd "$(dirname "$0")/../native"
package=${PREVIEW_PACKAGE:-invid-shell}
size=
if [[ ${1:-} =~ ^[0-9]+x[0-9]+$ ]]; then
  size=$1
  shift
elif [[ $package == invid-shell ]]; then
  size=1440x900
  [[ -z ${1:-} || ${1:-} =~ ^[a-z] ]] || { echo "size must be WIDTHxHEIGHT" >&2; exit 2; }
fi
# PREVIEW_APP names an already built preview (a copy, when the target
# folder is shared and another build may replace it meanwhile).
if [[ -n ${PREVIEW_APP:-} ]]; then
  app=$PREVIEW_APP
else
  # invid-shell's preview needs its fixture states (the preview feature).
  features=()
  if [[ $package == invid-shell ]]; then features=(--features preview); fi
  cargo build --locked -p "$package" "${features[@]}" --example preview
  app=${CARGO_TARGET_DIR:-target}/debug/examples/preview
fi
if (( $# == 0 )); then
  mapfile -t states < <("$app" 2>&1 | awk '/^  [a-z]/ { print $1 }')
  set -- "${states[@]}"
fi
# Each state with its size; the screen fits the largest.
pairs=() width=0 height=0
for state in "$@"; do
  at=${size:-$("$app" --size "$state")}
  pairs+=("$state" "$at")
  if (( ${at%x*} > width )); then width=${at%x*}; fi
  if (( ${at#*x} > height )); then height=${at#*x}; fi
done
mkdir -p target/preview
unset WAYLAND_DISPLAY
# The fixtures' "Today at 7:01 AM" are UTC times.
export TZ=UTC
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
xvfb-run -a -s "-screen 0 $((width + 64))x$((height + 64))x24" bash -eu -o pipefail -s "$app" "${pairs[@]}" <<'CAPTURE'
app=$1
shift
while (( $# )); do
  state=$1 size=$2
  shift 2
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
