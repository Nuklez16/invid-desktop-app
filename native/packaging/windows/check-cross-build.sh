#!/usr/bin/env bash
# Linux validation only. Never package GPUI's debug placeholder shaders.
set -euo pipefail
: "${GPUI_SHADERS_DIR:?Point GPUI_SHADERS_DIR at the verified shader directory}"
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
export GPUI_SHADERS_DIR=$(realpath -e "$GPUI_SHADERS_DIR")
target=x86_64-pc-windows-gnu
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CARGO_INCREMENTAL=0
(cd "$GPUI_SHADERS_DIR" && sha256sum --strict --check "$here/gpui-0.3.0.sha256")
cargo clippy --locked --target "$target" --workspace --all-targets -- -D warnings
cargo build --locked --target "$target" -p invid-shell --bin invid-shell
binary="${CARGO_TARGET_DIR:-target}/$target/debug/invid-shell.exe"
x86_64-w64-mingw32-objdump -p "$binary" > /dev/null
python3 - "$binary" "$here/gpui-0.3.0.sha256" <<'PY'
import hashlib
import mmap
import os
from pathlib import Path
import sys

with open(sys.argv[1], "rb") as exe, mmap.mmap(exe.fileno(), 0, access=mmap.ACCESS_READ) as image:
    entries = Path(sys.argv[2]).read_text().splitlines()
    if len(entries) != 16:
        raise SystemExit("Expected 16 shader objects.")
    for entry in entries:
        digest, name = entry.split()
        shader = (Path(os.environ["GPUI_SHADERS_DIR"]) / name).read_bytes()
        if (hashlib.sha256(shader).hexdigest() != digest or not shader.startswith(b"DXBC")
                or image.find(shader) < 0):
            raise SystemExit(f"Missing or invalid shader in executable: {name}")
print("Windows executable contains all 16 verified GPUI shaders.")
PY
