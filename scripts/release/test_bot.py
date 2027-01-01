"""The bot helper's way through a release, with stub programs: no key, bucket or network."""
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import bot
import desktop
import provenance

VERSION = desktop.VERSION
TOOLS = all(map(shutil.which, ("bash", "node", "sha256sum")))
ELF = """
x:     file format elf64-x86-64
  NEEDED               libc.so.6
  NEEDED               libgcc_s.so.1
    0x069691b4 0x00 02 GLIBC_2.34
    0x09691a75 0x00 03 GLIBC_2.2.5
"""
# Signs with a hash instead of a key; the matching verifier recomputes it.
SIGNER = """#!/usr/bin/env python3
import hashlib, pathlib, sys
assert sys.argv[1:4] == ["signer", "sign", "--app-version"]
data = pathlib.Path(sys.argv[5]).read_bytes()
pathlib.Path(sys.argv[5] + ".sig").write_text("signed " + sys.argv[4] + hashlib.sha256(data).hexdigest())
"""
VERIFIER = """#!/usr/bin/env python3
import hashlib, pathlib, sys
kind, version, path = sys.argv[1:]
ends = {"windows": "_x64-setup.exe", "deb": ".deb", "rpm": ".rpm", "appimage": ".AppImage",
        "bot-linux": f"invid-bot_{version}_linux-x64", "bot-windows": f"invid-bot_{version}_windows-x64.exe"}
data = pathlib.Path(path).read_bytes()
good = "signed " + version + hashlib.sha256(data).hexdigest()
sys.exit(not path.endswith(ends[kind]) or pathlib.Path(path + ".sig").read_text() != good)
"""
AWS = """#!/usr/bin/env python3
import os, pathlib, shutil, sys
bucket = pathlib.Path(os.environ["BUCKET"])
args = sys.argv[3:]
def place(name):
    return bucket / name.split("/", 3)[3] if name.startswith("s3://") else pathlib.Path(name)
if args[:2] == ["s3", "cp"]:
    target = place(args[3])
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(place(args[2]), target)
elif args[:2] == ["s3api", "head-object"]:
    if not (bucket / args[args.index("--key") + 1]).exists():
        sys.exit("An error occurred (404)")
else:
    sys.exit("Unexpected aws call")
"""
CURL = """#!/usr/bin/env python3
import os, pathlib, shutil, sys
url = next(a for a in sys.argv if a.startswith("https://updates.invid.au/"))
source = pathlib.Path(os.environ["BUCKET"]) / url.split("/", 3)[3].split("?")[0]
shutil.copyfile(source, sys.argv[sys.argv.index("-o") + 1])
"""


def program(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def checksum(path):
    Path(str(path) + ".sha256").write_text(f"{provenance.digest(path)}  {path.name}\n")


def windows_program(*libraries, delayed=(), machine=0x8664, subsystem=3):
    data = bytearray(0x600)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3c, 0x40)
    data[0x40:0x44] = b"PE\0\0"
    struct.pack_into("<HH", data, 0x44, machine, 1)
    struct.pack_into("<H", data, 0x54, 240)
    optional = 0x58
    struct.pack_into("<H", data, optional + 68, subsystem)
    struct.pack_into("<I", data, optional + 108, 16)
    # One section: address 0x1000 is file offset 0x200.
    struct.pack_into("<IIII", data, optional + 240 + 8, 0x400, 0x1000, 0x400, 0x200)
    text = 0x400
    for index, table, size, field, names in ((1, 0x200, 20, 12, libraries), (13, 0x300, 32, 4, delayed)):
        if names:
            struct.pack_into("<I", data, optional + 112 + 8 * index, table + 0xe00)
        for i, name in enumerate(names):
            struct.pack_into("<I", data, table + size * i + field, text + 0xe00)
            data[text:text + len(name)] = name
            text += len(name) + 1
    return bytes(data)


class Scratch(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)


def said(version="9.1.0", helper=True):
    """Stands in for running a program that can't run here."""
    answers = {"--version": f"invid-bot {version}"}
    if helper:
        answers["--about"] = f"invid-bot {version} helper\nConnects a bot."
    return patch.object(bot, "answer", side_effect=lambda binary, flag: answers.get(flag, ""))


class Binary(Scratch):
    def setUp(self):
        super().setUp()
        self.binary, self.out = self.root / "invid-bot", self.root / "out"
        self.out.mkdir()

    def refused(self, platform, message):
        with self.assertRaisesRegex(RuntimeError, message):
            bot.add(platform, self.binary, self.out, "9.1.0")
        self.assertEqual(list(self.out.iterdir()), [])

    def test_linux_needs_only_a_bare_debian(self):
        self.binary.write_bytes(b"program")
        faults = {"glibc 2.37": ELF.replace("GLIBC_2.34", "GLIBC_2.37"),
                  "private symbols": ELF.replace("GLIBC_2.34", "GLIBC_PRIVATE"),
                  "libpulse": ELF.replace("libgcc_s.so.1", "libpulse.so.0"),
                  "Linux x64": ELF.replace("x86-64", "littleaarch64")}
        with said():
            for message, wrong in faults.items():
                with self.subTest(message), patch.object(bot, "headers", return_value=wrong):
                    self.refused("linux", message)
            with patch.object(bot, "headers", return_value=ELF.replace("GLIBC_2.34", "GLIBC_2.36")):
                bot.add("linux", self.binary, self.out, "9.1.0")

    @unittest.skipUnless(shutil.which("objdump"), "objdump unavailable")
    def test_linux_refuses_what_is_no_program(self):
        self.binary.write_bytes(b"not a program")
        with said():
            self.refused("linux", "Linux x64")

    def test_windows_is_a_console_program_with_its_runtime(self):
        self.assertEqual(bot.pe_imports(windows_program(b"KERNEL32.dll", b"ws2_32.dll", delayed=[b"USER32.dll"])),
                         ["kernel32.dll", "ws2_32.dll", "user32.dll"])
        faults = [(windows_program(b"KERNEL32.dll", library), "C runtime") for library in (
            b"VCRUNTIME140.dll", b"VCRUNTIME140_1.dll", b"MSVCP140.dll", b"CONCRT140.dll", b"VCOMP140.DLL",
            b"ucrtbase.dll", b"api-ms-win-crt-heap-l1-1-0.dll")]
        faults += [(windows_program(b"KERNEL32.dll", delayed=[b"USER32.dll", b"VCRUNTIME140.dll"]), "C runtime"),
                   (windows_program(delayed=[b"VCRUNTIME140.dll"]), "C runtime"),
                   (windows_program(b"KERNEL32.dll", machine=0x14c), "Windows x64"),
                   (windows_program(b"KERNEL32.dll", subsystem=2), "console"),
                   (b"MZ", "readable"), (ELF.encode(), "Windows")]
        with said():
            for number, (data, message) in enumerate(faults):
                with self.subTest(number=number, message=message):
                    self.binary.write_bytes(data)
                    self.refused("windows", message)
            self.binary.write_bytes(windows_program(b"KERNEL32.dll", b"ws2_32.dll"))
            bot.add("windows", self.binary, self.out, "9.1.0")
        name = "invid-bot_9.1.0_windows-x64.exe"
        self.assertEqual({p.name for p in self.out.iterdir()}, {name, name + ".sha256"})

    def test_placeholder_or_wrong_version_is_refused_on_both(self):
        self.binary.write_bytes(windows_program(b"KERNEL32.dll"))
        with patch.object(bot, "headers", return_value=ELF):
            for platform in bot.BOTS:
                with said(helper=False):
                    self.refused(platform, "placeholder")
                with said(version="9.2.0"):
                    self.refused(platform, "not version")

    @unittest.skipIf(os.name == "nt", "runs a shell script")
    def test_added_once_under_its_release_name(self):
        """Runs the program itself; only its headers are stood in for."""
        placeholder = '#!/bin/sh\n[ "$1" = --version ] || exit 2\necho invid-bot 9.1.0\n'
        helper = '#!/bin/sh\ncase $1 in --version) echo invid-bot 9.1.0 ;; --about) echo invid-bot 9.1.0 helper ;; esac\n'
        with patch.object(bot, "headers", return_value=ELF):
            program(self.binary, placeholder)
            self.refused("linux", "placeholder")
            program(self.binary, helper)
            with self.assertRaisesRegex(RuntimeError, "Expected the built packages"):
                bot.add("linux", self.binary, self.root / "absent", "9.1.0")
            bot.add("linux", self.binary, self.out, "9.1.0")
            with self.assertRaisesRegex(RuntimeError, "Expected the built packages"):
                bot.add("linux", self.binary, self.out, "9.1.0")
        name = "invid-bot_9.1.0_linux-x64"
        self.assertEqual({p.name for p in self.out.iterdir()}, {name, name + ".sha256"})
        self.assertEqual((self.out / (name + ".sha256")).read_bytes(),
                         f"{provenance.digest(self.binary)}  {name}\n".encode())


@unittest.skipUnless(TOOLS, "bash, Node or sha256sum unavailable")
class Pipeline(Scratch):
    """Candidate, promotion, signing, validation and feeds over the real scripts."""

    def setUp(self):
        super().setUp()
        for name in ("native/packaging/sign-release.sh", "scripts/publish-linux-update.sh",
                     "scripts/publish-windows-update.sh", "scripts/upgrade-feed.sh"):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(bot.ROOT / name, target)
        (self.root / "package.json").write_text(json.dumps({"version": VERSION}))
        program(self.root / "node_modules/.bin/tauri", SIGNER)
        program(self.root / "native/target/release/invid-update", VERIFIER)
        for name, text in (("aws", AWS), ("curl", CURL), ("cargo", "#!/bin/sh\n")):
            program(self.root / "bin" / name, text)
        self.bucket = self.root / "bucket"
        self.env = {"PATH": f"{self.root}/bin:{Path(sys.executable).parent}:{os.environ['PATH']}",
                    "TMPDIR": str(self.root), "BUCKET": str(self.bucket), "TAURI_SIGNING_PRIVATE_KEY": "unused",
                    "R2_ACCOUNT_ID": "x", "AWS_ACCESS_KEY_ID": "x", "AWS_SECRET_ACCESS_KEY": "x"}
        before = os.getcwd()
        os.chdir(self.root)
        self.addCleanup(os.chdir, before)

    def script(self, *args):
        return subprocess.run(["bash", *map(str, args)], cwd=self.root, env=self.env, capture_output=True, text=True)

    def build(self, platform):
        """What the build job leaves behind, before the bot helper is added."""
        artifact = self.root / (platform + "-artifact")
        artifact.mkdir()
        for kind, (name, *_) in desktop.PACKAGES.items():
            if (kind == "windows") == (platform == "windows"):
                (artifact / name.format(VERSION)).write_bytes(kind.encode())
                checksum(artifact / name.format(VERSION))
        target, seed = (("x86_64-pc-windows-msvc", "seed_profile.exe") if platform == "windows"
                        else ("x86_64-unknown-linux-gnu", "seed_profile"))
        example = self.root / "native/target" / target / "debug/examples" / seed
        example.parent.mkdir(parents=True)
        example.write_bytes(b"seed")
        if platform == "windows":
            archive = self.root / f"zip-artifact/Invid.Desktop_{VERSION}_x64.zip"
            archive.parent.mkdir()
            archive.write_bytes(b"zip")
            checksum(archive)
        return artifact

    def add_bot(self, platform):
        path = self.root / (platform + "-artifact") / bot.BOTS[platform].format(VERSION)
        path.write_bytes(b"bot for " + platform.encode())
        checksum(path)
        return path

    def sign(self, platform):
        return self.script("native/packaging/sign-release.sh", platform, platform + "-artifact")

    def verify(self, repo, *args, **kwargs):
        subprocess.run(args, cwd=self.root, check=True)

    def signed(self):
        """Both platforms' signed files in one folder, as desktop.py downloads them."""
        files = self.root / "desktop"
        files.mkdir()
        for platform in bot.BOTS:
            self.build(platform)
            self.add_bot(platform)
            result = self.sign(platform)
            self.assertEqual(result.returncode, 0, result.stderr)
            for path in (self.root / (platform + "-artifact")).iterdir():
                shutil.copy(path, files)
        return files

    def test_candidate_carries_the_bot_through_promotion(self):
        for platform in bot.BOTS:
            with self.subTest(platform=platform), patch.object(provenance, "git", return_value="tree"):
                artifact = self.build(platform)
                with self.assertRaisesRegex(RuntimeError, "candidate file set"):
                    provenance.create(platform)
                shutil.rmtree("candidate")
                name = self.add_bot(platform).name
                provenance.create(platform)
                shutil.rmtree(artifact)
                shutil.rmtree("zip-artifact", ignore_errors=True)
                Path("candidate").rename("uploaded")
                with patch.dict(os.environ, {"GITHUB_RUN_ID": "2"}), patch.object(provenance, "check_run"), \
                        patch.object(provenance, "api", side_effect=[{"head_sha": "tree"}, {"tree": {"sha": "tree"}}]), \
                        patch.object(provenance, "download", side_effect=lambda n, a, to: shutil.copytree("uploaded", to)):
                    provenance.promote(platform, "1")
                self.assertTrue({name, name + ".sha256"} <= {p.name for p in artifact.iterdir()})
                self.assertEqual(self.sign(platform).returncode, 0)
                self.assertTrue((artifact / (name + ".sig")).is_file())
                for used in ("candidate", "uploaded", "profile-fixture"):
                    shutil.rmtree(used)

    def test_signing_refuses_missing_or_changed_bots(self):
        for platform in bot.BOTS:
            for fault in ("missing", "no checksum", "changed", "already signed"):
                with self.subTest(platform=platform, fault=fault):
                    artifact = self.build(platform)
                    path = self.add_bot(platform)
                    if fault == "missing":
                        path.unlink()
                    elif fault == "no checksum":
                        Path(str(path) + ".sha256").unlink()
                    elif fault == "changed":
                        path.write_bytes(b"changed")
                    else:
                        Path(str(path) + ".sig").write_text("old")
                    self.assertNotEqual(self.sign(platform).returncode, 0)
                    # The packages before it were fine: the bot helper is what was refused.
                    signed = [p for p in artifact.glob("Invid*.sig")]
                    self.assertEqual(len(signed), 1 if platform == "windows" else 3)
                    for used in (artifact, self.root / "native/target" / (
                            "x86_64-pc-windows-msvc" if platform == "windows" else "x86_64-unknown-linux-gnu"),
                            self.root / "zip-artifact"):
                        shutil.rmtree(used, ignore_errors=True)

    def test_validation_lists_bots_and_refuses_every_fault(self):
        files = self.signed()
        with patch.object(desktop, "cmd", side_effect=self.verify):
            feeds, assets = desktop.validate_desktop(files)
            self.assertEqual({p.name for p in assets}, {p.name for p in files.iterdir()})
            self.assertEqual(len(assets), 18)
            for platform, name in bot.BOTS.items():
                path = files / name.format(VERSION)
                other = files / next(n for p, n in bot.BOTS.items() if p != platform).format(VERSION)
                faults = {path: b"changed", Path(str(path) + ".sha256"): other.read_bytes(),
                          Path(str(path) + ".sig"): Path(str(other) + ".sig").read_bytes()}
                for file, wrong in faults.items():
                    good = file.read_bytes()
                    for content in (wrong, b"", None):
                        with self.subTest(file=file.name, content=content):
                            file.unlink()
                            if content is not None:
                                file.write_bytes(content)
                            with self.assertRaises((RuntimeError, subprocess.CalledProcessError)):
                                desktop.validate_desktop(files)
                            file.write_bytes(good)
            for extra in ("invid-bot_1.0.0_linux-x64", bot.BOTS["linux"].format(VERSION) + ".tar.gz"):
                (files / extra).write_text("unexpected")
                with self.assertRaisesRegex(RuntimeError, "Unexpected release file set"):
                    desktop.validate_desktop(files)
                (files / extra).unlink()
            desktop.validate_desktop(files)
        self.assertNotIn("bot", json.dumps(feeds))

    def test_no_bot_ever_reaches_a_feed(self):
        self.assertFalse([p for p in desktop.PACKAGES.values() if "bot" in str(p)])
        files = self.signed()
        with patch.object(desktop, "cmd", side_effect=self.verify):
            feeds, _ = desktop.validate_desktop(files)
        platforms = {"windows-x64": {"windows-x86_64"},
                     "linux-x64": {"linux-x86_64-appimage", "linux-x86_64-deb", "linux-x86_64-rpm"}}
        hashes = {provenance.digest(files / name.format(VERSION)) for name in bot.BOTS.values()}
        for prefix, expected in platforms.items():
            legacy = self.bucket / prefix / "latest.json"
            legacy.parent.mkdir(parents=True)
            legacy.write_text('{"version":"1.0.0"}')
            result = self.script(f"scripts/publish-{prefix.split('-')[0]}-update.sh", files)
            self.assertEqual(result.returncode, 0, result.stderr)
            feed = json.loads((self.bucket / prefix / "stable-v1.json").read_text())
            self.assertEqual(feed, feeds[prefix])
            self.assertEqual(set(feed["platforms"]), expected)
            uploaded = list((self.bucket / prefix / VERSION).iterdir())
            self.assertEqual(len(uploaded), len(expected))
            for path in uploaded:
                self.assertNotIn(provenance.digest(path), hashes)
                self.assertNotIn("bot", path.name)
            self.assertEqual(legacy.read_text(), '{"version":"1.0.0"}')
        self.assertEqual({p.name for p in self.bucket.iterdir()}, set(platforms))


if __name__ == "__main__":
    unittest.main()
