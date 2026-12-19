#!/usr/bin/env python3
"""Exercise the installed native UI using AT-SPI and QEMU's virtual input devices."""
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import time

os.environ.update(XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}",
                  DBUS_SESSION_BUS_ADDRESS=f"unix:path=/run/user/{os.getuid()}/bus",
                  WAYLAND_DISPLAY="wayland-0", XDG_SESSION_TYPE="wayland", XDG_CURRENT_DESKTOP="GNOME")
os.environ.pop("DISPLAY", None)
import pyatspi  # noqa: E402

REPORT = {"checks": [], "environment": {}}
SIGNED_IN = False
ACCOUNT_ATTEMPTED = False
APP = None


def record(name, status, detail=""):
    REPORT["checks"].append({"feature": name, "status": status, "detail": detail})
    Path("report.json").write_text(json.dumps(REPORT, indent=2))
    print(f"{status}: {name}: {detail}", flush=True)


def cmd(args, **kw):
    return subprocess.check_output(args, text=True, **kw).strip()


class QMP:
    def __init__(self):
        self.sock = socket.create_connection(("10.0.2.2", 4444), timeout=15)
        self.stream = self.sock.makefile("rwb", buffering=0)
        json.loads(self.stream.readline())
        self.call("qmp_capabilities")

    def call(self, command, arguments=None):
        self.stream.write((json.dumps({"execute": command, "arguments": arguments or {}}) + "\n").encode())
        while True:
            item = json.loads(self.stream.readline())
            if "error" in item:
                raise RuntimeError(f"QMP {command} failed")
            if "return" in item:
                return item["return"]

    def key(self, *keys):
        self.call("send-key", {"keys": [{"type": "qcode", "data": k} for k in keys], "hold-time": 80})
        time.sleep(0.22)

    def text(self, value):
        # Used only for the supplied demo account and ASCII synthetic fixtures.
        for char in value:
            if char.isascii() and char.isalnum():
                self.key(*(["shift", char.lower()] if char.isupper() else [char]))
            else:
                raise RuntimeError("Test input requires an unsupported virtual key")

    def screenshot(self, name):
        if ACCOUNT_ATTEMPTED:
            raise RuntimeError("Screenshots are forbidden while an account is signed in")
        self.call("screendump", {"filename": str(Path(sys.argv[1]) / f"{name}.png"), "format": "png"})


Q = None


def nodes(all_apps=False):
    root = pyatspi.Registry.getDesktop(0)
    found = []

    def visit(node, depth=0):
        if node is None or depth > 18 or len(found) > 3000:
            return
        found.append(node)
        try:
            for child in node:
                visit(child, depth + 1)
        except Exception:
            pass

    for application in root:
        try:
            if all_apps or (APP is not None and application.get_process_id() == APP.pid):
                visit(application)
        except Exception:
            pass
    return found


def find(name, timeout=15, all_apps=False):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        for node in nodes(all_apps):
            if node.name == name:
                return node
        time.sleep(0.3)
    raise RuntimeError(f"Missing expected control: {name}")


def click(name, all_apps=False):
    node = find(name, all_apps=all_apps)
    try:
        action = node.queryAction()
        if action.nActions and action.doAction(0):
            time.sleep(0.5)
            return
    except NotImplementedError:
        pass
    if node.queryComponent().grabFocus():
        Q.key("ret")
        return
    raise RuntimeError(f"Cannot activate expected control: {name}")


def focus(name):
    node = find(name)
    if not node.queryComponent().grabFocus():
        raise RuntimeError(f"Cannot focus expected field: {name}")
    time.sleep(0.2)


def test(name, action):
    try:
        action()
        record(name, "PASS")
        return True
    except Exception as exc:
        # No exception messages from DBus/HTTP may expose account text.
        detail = str(exc) if isinstance(exc, RuntimeError) else type(exc).__name__
        record(name, "FAIL", detail)
        return False


def launch():
    global APP
    APP = subprocess.Popen(["/usr/bin/invid-desktop-app"], stdout=open("app-private.log", "a"), stderr=subprocess.STDOUT)


def main():
    global Q, SIGNED_IN, ACCOUNT_ATTEMPTED
    Q = QMP()
    REPORT["environment"] = {
        "os": cmd(["cat", "/etc/fedora-release"]),
        "kernel": cmd(["uname", "-r"]),
        "versions": cmd(["rpm", "-q", "invid-desktop", "gnome-shell", "mutter", "xdg-desktop-portal-gnome", "pipewire"]),
        "selinux": cmd(["getenforce"]),
        "sessions": cmd(["loginctl", "list-sessions", "--no-legend"]),
        "wayland_socket": Path(os.environ["XDG_RUNTIME_DIR"], "wayland-0").is_socket(),
        "app_display": os.environ.get("DISPLAY", "unset"),
    }
    record("Fedora GNOME session with native Wayland socket", "PASS" if REPORT["environment"]["wayland_socket"] else "FAIL")
    # Autologin has no PAM password; unlock this disposable user's fresh keyring.
    subprocess.run(["gnome-keyring-daemon", "--unlock", "--components=secrets"],
                   input=secrets.token_urlsafe(32).encode(), stdout=subprocess.DEVNULL, check=True)
    # GNOME's initial overview must not consume app keyboard input.
    Q.key("esc")
    launch()
    if not test("First launch exposes named setup controls", lambda: (find("Create profile", 40), find("Quit"))):
        Q.screenshot("setup-failure")
        REPORT["signed_out_accessibility"] = [{"role": n.getRoleName(), "name": n.name} for n in nodes()]
        Path("report.json").write_text(json.dumps(REPORT, indent=2))
        return
    Q.screenshot("setup")
    if not test("Create a protected profile and show login", lambda: (click("Create profile"), find("Username or email", 40), find("Password"), find("Log in"))):
        Q.screenshot("profile-failure")
        return
    Q.screenshot("login")

    def clipboard():
        focus("Username or email")
        sample = "Café 日本語 👋"
        subprocess.run(["wl-copy", "--", sample], check=True)
        Q.key("ctrl", "v")
        field = find("Username or email").queryText()
        if field.getText(0, -1) != sample:
            raise RuntimeError("Unicode clipboard paste did not preserve text")
        Q.key("ctrl", "a")
        Q.key("ctrl", "c")
        if cmd(["wl-paste", "--no-newline"]) != sample:
            raise RuntimeError("Clipboard copy did not preserve text")
        Q.key("ctrl", "x")
        if find("Username or email").queryText().getText(0, -1):
            raise RuntimeError("Cut did not clear the field")
        Q.key("ctrl", "z")
        if find("Username or email").queryText().getText(0, -1) != sample:
            raise RuntimeError("Undo did not restore Unicode text")
        Q.key("ctrl", "a")
        Q.key("backspace")
    test("Wayland Unicode clipboard, cut, copy and undo", clipboard)

    def modes():
        Q.key("ctrl", "2")
        find("Switch server")
        find("Connect to a server")
        Q.key("ctrl", "1")
        find("Username or email")
    test("Keyboard switches Messages and Voice modes", modes)

    def settings():
        click("Account menu")
        click("Settings")
        for name in ["Messages", "Voice audio", "Voice sounds", "Hotkeys", "Away", "Notifications", "Security", "Advanced"]:
            click(name)
        Q.key("esc")
    Q.key("esc")
    Q.key("ctrl", "1")

    def singleton():
        other = subprocess.run(["/usr/bin/invid-desktop-app"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
        if other.returncode:
            raise RuntimeError("Second launch failed")
        if APP.poll() is not None:
            raise RuntimeError("Original app exited")
        find("Username or email")
    test("Second launch activates the existing process", singleton)

    def portal():
        probe = Path("fedora-fixtures/bin/gnome_portal_probe")
        if not probe.exists():
            raise RuntimeError("Capture fixture unavailable")
        process = subprocess.Popen([str(probe.resolve())], env={**os.environ, "INVID_GNOME_QA": "1"},
                                   stdout=open("portal.log", "w"), stderr=subprocess.STDOUT)
        try:
            time.sleep(5)
            Q.screenshot("portal-consent")
            REPORT["portal_controls"] = [{"role": n.getRoleName(), "name": n.name} for n in nodes(True)]
            for candidate in ["Entire Screen", "Entire screen", "Built-in display", "Virtual-1"]:
                try:
                    find(candidate, timeout=1, all_apps=True)
                    click(candidate, all_apps=True)
                    break
                except RuntimeError:
                    pass
            click("Share", all_apps=True)
            for _ in range(10):
                Q.key("meta_l")
                time.sleep(1)
                Q.key("esc")
                if process.poll() is not None:
                    break
            if process.wait(timeout=45):
                raise RuntimeError("Capture fixture did not receive changing frames")
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            Q.key("esc")
            REPORT["portal_probe_log"] = Path("portal.log").read_text(errors="replace")[-3000:]
    if Path("fedora-fixtures/bin/gnome_portal_probe").exists():
        test("GNOME screen-sharing consent and changing PipeWire frames", portal)
    else:
        record("GNOME screen-sharing consent and changing PipeWire frames", "NOT_RUN", "UI baseline without compiled fixtures")

    credentials = json.loads(Path(".qa-account.json").read_text())
    if credentials["username"] and credentials["password"]:
        def login():
            global SIGNED_IN, ACCOUNT_ATTEMPTED
            Q.key("ctrl", "1")
            focus("Username or email")
            ACCOUNT_ATTEMPTED = True
            Q.key("ctrl", "a")
            Q.text(credentials["username"])
            Q.key("tab")
            Q.text(credentials["password"])
            # Check protected accessibility before submitting, without saving any field values.
            for node in nodes():
                try:
                    if node.name == "Password" and credentials["password"] in node.queryText().getText(0, -1):
                        raise RuntimeError("Password was exposed by accessibility")
                except NotImplementedError:
                    pass
            SIGNED_IN = True
            click("Log in")
            find("Search conversations", 45)
            find("Friends")
            find("Account menu")
        if test("Live account login and inbox controls", login):
            test("All eight settings panels open", settings)
            Q.key("esc")
            test("Live friends screen opens", lambda: click("Friends"))
            def logout():
                global SIGNED_IN
                click("Account menu")
                click("Sign out")
                find("Username or email", 30)
                SIGNED_IN = False
            test("Sign out returns to login", logout)
    else:
        record("Live account login", "BLOCKED", "No QA account secrets provided")
    for feature in ["Messaging, files, search and moderation against isolated peers",
                    "Voice loopback, mute/deafen, reconnect and stream audio",
                    "GNOME global shortcut consent and background hotkeys",
                    "Notifications, autostart, lock/unlock and suspend",
                    "Physical microphone, GPU, Bluetooth and multi-monitor hardware"]:
        record(feature, "NOT_RUN", "Pending the baseline VM checks")


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        record("Guest harness", "FAIL", type(exc).__name__)
    finally:
        if not ACCOUNT_ATTEMPTED and Path("app-private.log").exists():
            REPORT["signed_out_startup_log"] = Path("app-private.log").read_text(errors="replace")[-12000:]
        Path("report.json").write_text(json.dumps(REPORT, indent=2))
        if APP is not None and APP.poll() is None:
            APP.terminate()
        Path(".qa-account.json").unlink(missing_ok=True)
    sys.exit(1 if any(c["status"] == "FAIL" for c in REPORT["checks"]) else 0)
