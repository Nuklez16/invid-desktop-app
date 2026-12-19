#!/usr/bin/env python3
"""Boot an actual Fedora VM. Only explicitly sanitized evidence leaves the guest."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import secrets
import socket
import signal
import subprocess
import time

IMAGE = "https://download.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2"
IMAGE_SHA = "50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0"
RPM_SHA = "11f06d5275e04d6d05a1f1feb5b96388781eedced60956dd4ea3ad41da1e7d8a"
RPM = f"https://updates.invid.au/linux-x64/1.2.9/InvidDesktop-{RPM_SHA}-x86_64.rpm"
RPM_MIRROR = "https://github.com/Nuklez16/invid-desktop-app/releases/download/v1.2.9/Invid.Desktop-1.2.9-1.x86_64.rpm"
ROOT = Path(__file__).resolve().parent
TMP = Path(os.environ["RUNNER_TEMP"]) / "fedora-gnome-private"
REPORT = Path(os.environ["RUNNER_TEMP"]) / "fedora-gnome-report"
INTERACTIVE = os.environ.get("INVID_QA_INTERACTIVE") == "1"


def run(args, **kwargs):
    return subprocess.run([str(a) for a in args], check=True, **kwargs)


def download(url, path, digest):
    headers = TMP / f"{path.name}.headers"
    try:
        run(["curl", "--fail", "--location", "--retry", "3", "--silent", "--show-error",
             "--max-time", "180", "--dump-header", headers,
             "--user-agent", "Invid Desktop native updater", url, "-o", path])
    finally:
        if url == RPM and headers.exists():
            allowed = ("http/", "server:", "cf-mitigated:", "content-type:", "cf-ray:")
            (REPORT / "r2-response.txt").write_text("\n".join(
                line for line in headers.read_text().splitlines() if line.lower().startswith(allowed)))
    with path.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual != digest:
        raise RuntimeError(f"Checksum mismatch: {path.name}")


def main():
    os.umask(0o077)
    TMP.mkdir(mode=0o700)
    REPORT.mkdir(mode=0o700)
    vm = None
    ssh = ["ssh", "-i", TMP / "key", "-p", "22222", "-o", "ConnectTimeout=5",
           "-o", "StrictHostKeyChecking=accept-new", "-o", f"UserKnownHostsFile={TMP}/known_hosts", "qa@127.0.0.1"]
    scp = ["scp", "-i", TMP / "key", "-P", "22222", "-o", "StrictHostKeyChecking=accept-new",
           "-o", f"UserKnownHostsFile={TMP}/known_hosts"]
    try:
        download(IMAGE, TMP / "disk.qcow2", IMAGE_SHA)
        source = RPM_MIRROR if INTERACTIVE else RPM
        try:
            download(source, TMP / "invid.rpm", RPM_SHA)
        except subprocess.CalledProcessError:
            source = RPM_MIRROR
            print("R2 download failed from CI; checking the identical GitHub release asset", flush=True)
            download(RPM_MIRROR, TMP / "invid.rpm", RPM_SHA)
        run(["qemu-img", "resize", TMP / "disk.qcow2", "24G"])
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", TMP / "key"])
        public_key = (TMP / "key.pub").read_text().strip()
        desktop_password = secrets.token_hex(16)
        password_hash = subprocess.check_output(["openssl", "passwd", "-6", "-stdin"], input=desktop_password + "\n", text=True).strip()
        (TMP / "user-data").write_text("#cloud-config\n" + json.dumps({
            "users": [{"name": "qa", "groups": "wheel", "shell": "/bin/bash", "lock_passwd": False,
                       "hashed_passwd": password_hash,
                       "sudo": "ALL=(ALL) NOPASSWD:ALL", "ssh_authorized_keys": [public_key]}],
            "ssh_pwauth": False,
        }))
        (TMP / "meta-data").write_text("instance-id: invid-fedora-gnome\nlocal-hostname: invid-fedora-gnome\n")
        run(["cloud-localds", TMP / "seed.img", TMP / "user-data", TMP / "meta-data"])
        kvm = os.path.exists("/dev/kvm")
        if kvm:
            run(["sudo", "chmod", "666", "/dev/kvm"])
        accel = "kvm" if kvm else "tcg"
        (REPORT / "provenance.json").write_text(json.dumps({
            "fedora_image": IMAGE, "image_sha256": IMAGE_SHA, "rpm_sha256": RPM_SHA,
            "release": "1.2.9", "rpm_source": source, "r2_download_passed": source == RPM,
            "accelerator": accel, "commit": os.environ.get("GITHUB_SHA"),
        }, indent=2))
        print(f"Starting Fedora 45 with {accel}, virtual GPU and audio", flush=True)
        log = (TMP / "qemu.log").open("w")
        vm = subprocess.Popen([
            "qemu-system-x86_64", "-machine", f"q35,accel={accel}", "-cpu", "host" if kvm else "max",
            "-smp", "2", "-m", "4096", "-display", "none", "-vga", "virtio",
            "-device", "qemu-xhci", "-device", "usb-tablet", "-device", "usb-kbd",
            "-audiodev", "driver=none,id=audio0", "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=audio0",
            "-drive", f"file={TMP}/disk.qcow2,if=virtio,format=qcow2",
            "-drive", f"file={TMP}/seed.img,if=virtio,format=raw,readonly=on",
            "-netdev", "user,id=net0,hostfwd=tcp:127.0.0.1:22222-:22",
            "-device", "virtio-net-pci,netdev=net0", "-qmp", "tcp:127.0.0.1:4444,server=on,wait=off",
            "-serial", f"file:{TMP}/serial.log", "-monitor", "none",
            *(["-vnc", "127.0.0.1:1"] if INTERACTIVE else []),
        ], stdout=log, stderr=subprocess.STDOUT)
        for _ in range(180):
            if vm.poll() is not None:
                print((TMP / "qemu.log").read_text())
                raise RuntimeError("QEMU exited before SSH")
            if subprocess.run(ssh + ["true"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                break
            time.sleep(3)
        else:
            raise RuntimeError("Guest SSH did not become ready")
        initialized = subprocess.run(ssh + ["sudo cloud-init status --wait --format json"], capture_output=True, text=True)
        (REPORT / "cloud-init.json").write_text(initialized.stdout)
        if initialized.returncode not in (0, 2):
            raise RuntimeError("Cloud-init failed")
        run(scp + [TMP / "invid.rpm", ROOT / "bootstrap.sh", ROOT / "session.sh", ROOT / "guest.py", "qa@127.0.0.1:"])
        run(ssh + ["sudo bash /home/qa/bootstrap.sh"])
        # A normal GDM password login lets PAM unlock the persistent desktop keyring.
        with socket.create_connection(("127.0.0.1", 4444), timeout=15) as control:
            stream = control.makefile("rwb", buffering=0)
            json.loads(stream.readline())
            def qmp(command, arguments=None):
                stream.write((json.dumps({"execute": command, "arguments": arguments or {}}) + "\n").encode())
                while True:
                    reply = json.loads(stream.readline())
                    if "error" in reply:
                        raise RuntimeError("Virtual display control failed")
                    if "return" in reply:
                        return reply["return"]
            def key(code):
                qmp("send-key", {"keys": [{"type": "qcode", "data": code}], "hold-time": 60})
                time.sleep(0.12)
            qmp("qmp_capabilities")
            time.sleep(8)
            key("ret")
            time.sleep(2)
            for char in desktop_password:
                key(char)
            key("ret")
            for _ in range(60):
                if subprocess.run(ssh + ["test -S /run/user/1000/wayland-0"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                    break
                time.sleep(2)
            else:
                qmp("screendump", {"filename": str(REPORT / "gdm-login-failure.png"), "format": "png"})
                raise RuntimeError("GDM did not start the QA Wayland session")
            stream.close()
        run(ssh + ["bash /home/qa/session.sh"])
        if INTERACTIVE:
            from remote import serve
            serve(ssh, scp, vm)
            return
        if Path("fedora-fixtures.tar.gz").exists():
            run(scp + ["fedora-fixtures.tar.gz", "qa@127.0.0.1:"])
            run(ssh + ["tar -xzf fedora-fixtures.tar.gz"])
            run(scp + [ROOT / "protocol.sh", ROOT / "protocol.py", ROOT / "signature-fixtures.py", "qa@127.0.0.1:fedora-fixtures/"])
            run(scp + ["-r", ROOT / "fixtures", "qa@127.0.0.1:fedora-fixtures/"])
            with (REPORT / "isolated-functional-tests.log").open("w") as output:
                protocol = subprocess.run(ssh + ["bash fedora-fixtures/protocol.sh"], stdout=output, stderr=subprocess.STDOUT)
            (REPORT / "isolated-functional-tests.json").write_text(json.dumps({"passed": protocol.returncode == 0}))
            run(scp + ["qa@127.0.0.1:protocol-results.json", REPORT / "protocol-results.json"])
        credentials = {"username": os.environ.get("INVID_FEDORA_QA_USERNAME", ""),
                       "password": os.environ.get("INVID_FEDORA_QA_PASSWORD", "")}
        (TMP / "account.json").write_text(json.dumps(credentials))
        run(scp + [TMP / "account.json", "qa@127.0.0.1:.qa-account.json"])
        # The guest script never prints account data or signed-in accessibility trees.
        result = subprocess.run(ssh + [f"timeout --signal=INT --kill-after=15s 900s python3 /home/qa/guest.py {REPORT}"])
        run(scp + ["qa@127.0.0.1:report.json", REPORT / "features.json"])
        if result.returncode or (Path("fedora-fixtures.tar.gz").exists() and protocol.returncode):
            raise RuntimeError("Fedora feature checks failed; see sanitized report")
    finally:
        if vm is not None:
            vm.terminate()
            try:
                vm.wait(timeout=20)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait()
        # Includes credentials, SSH keys, private app logs, and the entire guest profile.
        shutil.rmtree(TMP)
        subprocess.run(["python3", str(ROOT / "report.py"), str(REPORT)], check=True)
        if INTERACTIVE:
            (Path(os.environ["RUNNER_TEMP"]) / "fedora-remote-finished").touch()


if __name__ == "__main__":
    def stop(*_):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, stop)
    main()
