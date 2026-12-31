"""Check the built bot helper and put it, with its checksum, beside the packages.

invid-bot is a release download only. It is not one of fixture.PACKAGES, which
name what the update feeds offer, and it must never become one.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess

ROOT = Path(__file__).resolve().parents[2]
BOTS = {"linux": "invid-bot_{}_linux-x64", "windows": "invid-bot_{}_windows-x64.exe"}
# Debian 12's glibc, and the only libraries a bare install is sure to have.
GLIBC = (2, 36)
LIBRARIES = {"libc.so.6", "libm.so.6", "libgcc_s.so.1", "libdl.so.2", "libpthread.so.0",
             "librt.so.1", "ld-linux-x86-64.so.2"}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check_elf(headers):
    """Takes the output of objdump -p."""
    require("file format elf64-x86-64" in headers, "The bot helper must be a Linux x64 program")
    needed = set(re.findall(r"^\s*NEEDED\s+(\S+)", headers, re.M))
    require(needed <= LIBRARIES, "Not on a bare Debian 12: " + ", ".join(sorted(needed - LIBRARIES)))
    versions = [tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_([0-9.]+)", headers)]
    newest = max(versions, default=(0,))
    require(newest <= GLIBC, "Needs glibc " + ".".join(map(str, newest)) + ", newer than Debian 12's")


def pe_imports(data):
    """The DLLs a Windows x64 console program loads at start."""
    header = struct.unpack_from("<I", data, 0x3c)[0]
    require(data[:2] == b"MZ" and data[header:header + 4] == b"PE\0\0" and
            struct.unpack_from("<H", data, header + 4)[0] == 0x8664, "The bot helper must be a Windows x64 program")
    count, optional_size = (struct.unpack_from("<H", data, header + at)[0] for at in (6, 20))
    optional = header + 24
    # Subsystem 3 is a console program; 2 would lose its output.
    require(struct.unpack_from("<H", data, optional + 68)[0] == 3, "The bot helper must be a console program")
    sections = [struct.unpack_from("<IIII", data, optional + optional_size + 40 * i + 8) for i in range(count)]

    def offset(address):
        for size, start, raw_size, raw in sections:
            if start <= address < start + max(size, raw_size):
                return address - start + raw
        raise RuntimeError("Unreadable import table")

    names = []
    table = struct.unpack_from("<I", data, optional + 120)[0]
    entry = offset(table) if table else None
    while entry is not None:
        name = struct.unpack_from("<I", data, entry + 12)[0]
        if not name:
            break
        start = offset(name)
        names.append(data[start:data.index(b"\0", start)].decode("ascii").lower())
        entry += 20
    return names


def check_pe(data):
    runtime = [name for name in pe_imports(data)
               if name.startswith(("vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt-"))]
    require(not runtime, "The C runtime must be linked in: " + ", ".join(runtime))


def add(platform, binary, directory, version):
    if platform == "windows":
        check_pe(binary.read_bytes())
    else:
        check_elf(subprocess.check_output(["objdump", "-p", str(binary)], text=True))
    said = subprocess.check_output([str(binary.resolve()), "--version"], text=True, timeout=60).strip()
    require(said == "invid-bot " + version, f"The bot helper calls itself {said!r}, not version {version}")
    target = directory / BOTS[platform].format(version)
    checksum = Path(str(target) + ".sha256")
    require(directory.is_dir() and not target.exists() and not checksum.exists(),
            "Expected the built packages, without a bot helper")
    shutil.copy(binary, target)
    # Bytes: Windows would otherwise end the line with a carriage return.
    checksum.write_bytes(f"{hashlib.sha256(target.read_bytes()).hexdigest()}  {target.name}\n".encode())
    print(target.name, target.stat().st_size, "bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=BOTS)
    parser.add_argument("binary", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    add(args.platform, args.binary, args.directory, json.loads((ROOT / "package.json").read_text())["version"])


if __name__ == "__main__":
    main()
