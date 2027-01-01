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
# The Visual C++ runtime, which a bare Windows may lack.
RUNTIME = ("vcruntime", "msvcp", "concrt", "vcomp", "ucrtbase", "api-ms-win-crt-")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check_elf(headers):
    """Takes the output of objdump -p."""
    require("file format elf64-x86-64" in headers, "The bot helper must be a Linux x64 program")
    needed = set(re.findall(r"^\s*NEEDED\s+(\S+)", headers, re.M))
    require(needed <= LIBRARIES, "Not on a bare Debian 12: " + ", ".join(sorted(needed - LIBRARIES)))
    require("GLIBC_PRIVATE" not in headers, "Needs glibc's private symbols, which change between releases")
    versions = [tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_([0-9.]+)", headers)]
    newest = max(versions, default=(0,))
    require(newest <= GLIBC, "Needs glibc " + ".".join(map(str, newest)) + ", newer than Debian 12's")


def pe_imports(data):
    """The DLLs a Windows x64 console program names, at start or loaded on first use."""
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

    # Data directory, its entries' size and where each keeps its DLL's name:
    # imports, then delay-loaded imports.
    names = []
    directories = struct.unpack_from("<I", data, optional + 108)[0]
    for index, size, field in ((1, 20, 12), (13, 32, 4)):
        table = struct.unpack_from("<I", data, optional + 112 + 8 * index)[0] if index < directories else 0
        if not table:
            continue
        entry = offset(table)
        while name := struct.unpack_from("<I", data, entry + field)[0]:
            start = offset(name)
            names.append(data[start:data.index(b"\0", start)].decode("ascii").lower())
            entry += size
    return names


def check_pe(data):
    try:
        names = pe_imports(data)
    except (struct.error, ValueError) as error:
        raise RuntimeError("The bot helper is not a readable Windows program") from error
    runtime = [name for name in names if name.startswith(RUNTIME)]
    require(not runtime, "The C runtime must be linked in: " + ", ".join(runtime))


def headers(binary):
    result = subprocess.run(["objdump", "-p", str(binary)], capture_output=True, text=True)
    require(result.returncode == 0, "The bot helper must be a Linux x64 program")
    return result.stdout


def answer(binary, flag):
    """What the program prints, or nothing if it refuses the flag."""
    result = subprocess.run([str(binary.resolve()), flag], stdout=subprocess.PIPE, text=True, timeout=60)
    return result.stdout.strip() if result.returncode == 0 else ""


def add(platform, binary, directory, version):
    if platform == "windows":
        check_pe(binary.read_bytes())
    else:
        check_elf(headers(binary))
    said = answer(binary, "--version")
    require(said == "invid-bot " + version, f"The bot helper calls itself {said!r}, not version {version}")
    # Only the real helper answers --about (native/bot/src/main.rs).
    require(answer(binary, "--about").split("\n")[0].rstrip() == f"invid-bot {version} helper",
            "This invid-bot is a placeholder, not the working helper: it must not be released")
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
