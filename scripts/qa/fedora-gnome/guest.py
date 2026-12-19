#!/usr/bin/env python3
"""Exercise the installed native UI using AT-SPI and QEMU's virtual input devices."""
import json
import array
import math
import os
from pathlib import Path
import socket
import subprocess
import sys
import time
import wave
import urllib.request
import urllib.error

os.environ.update(XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}",
                  DBUS_SESSION_BUS_ADDRESS=f"unix:path=/run/user/{os.getuid()}/bus",
                  WAYLAND_DISPLAY="wayland-0", XDG_SESSION_TYPE="wayland", XDG_CURRENT_DESKTOP="GNOME")
os.environ.pop("DISPLAY", None)
for candidate in Path(os.environ["XDG_RUNTIME_DIR"]).glob("wayland-*"):
    if candidate.is_socket():
        os.environ["WAYLAND_DISPLAY"] = candidate.name
        break
import pyatspi  # noqa: E402
from gi.repository import GLib  # noqa: E402
import dbus  # noqa: E402

REPORT = {"checks": [], "environment": {}}
SIGNED_IN = False
ACCOUNT_ATTEMPTED = False
APP = None
TRACE_CLIPBOARD = os.environ.get("INVID_QA_TRACE_CLIPBOARD") == "1"


def record(name, status, detail=""):
    REPORT["checks"].append({"feature": name, "status": status, "detail": detail})
    Path("report.json").write_text(json.dumps(REPORT, indent=2))
    print(f"{status}: {name}: {detail}", flush=True)


def cmd(args, **kw):
    kw.setdefault("timeout", 30)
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
        # QMP acknowledges queued input before the guest has received every
        # press/release. Chords take longer than a single key. Wait for the
        # full sequence before inspecting UI state or replacing the clipboard.
        time.sleep(0.2 * len(keys) + 0.15)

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
    context = GLib.MainContext.default()
    for _ in range(100):
        if not context.pending():
            break
        context.iteration(False)
    root = pyatspi.Registry.getDesktop(0)
    root.clearCache()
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
                application.clearCache()
                visit(application)
        except Exception:
            pass
    return found


def find(name, timeout=15, all_apps=False, role=None):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        for node in nodes(all_apps):
            if node.name == name and (role is None or node.getRoleName() == role):
                return node
        time.sleep(0.3)
    raise RuntimeError(f"Missing expected control: {name}")


def click(name, all_apps=False, role=None):
    node = find(name, all_apps=all_apps, role=role)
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
    print(f"START: {name}", flush=True)
    try:
        action()
        record(name, "PASS")
        return True
    except Exception as exc:
        # No exception messages from DBus/HTTP may expose account text.
        detail = (str(exc) or type(exc).__name__) if isinstance(exc, RuntimeError) else type(exc).__name__
        record(name, "FAIL", detail)
        return False


def launch():
    global APP
    app_env = dict(os.environ)
    if TRACE_CLIPBOARD:
        app_env["WAYLAND_DEBUG"] = "client"
    APP = subprocess.Popen(["/usr/bin/invid-desktop-app"], env=app_env,
                           stdout=open("app-private.log", "a"), stderr=subprocess.STDOUT)
    time.sleep(2)
    Q.key("esc")
    Q.key("alt", "tab")


def restart(expected):
    APP.terminate()
    APP.wait(timeout=15)
    launch()
    find(expected, 45)


def open_settings(tab):
    Q.key("ctrl", "1")
    click("Account menu")
    click("Settings")
    click(tab, role="page tab")


def audio_capture(action):
    path = Path("speaker-samples.raw")
    with path.open("wb") as output:
        capture = subprocess.Popen(["parec", "--device=@DEFAULT_MONITOR@", "--format=s16le", "--rate=48000", "--channels=2"],
                                   stdout=output, stderr=subprocess.DEVNULL)
        try:
            time.sleep(0.5)
            action()
            time.sleep(3)
        finally:
            capture.terminate()
            capture.wait(timeout=5)
    samples = array.array("h", path.read_bytes())
    if not samples or max(abs(value) for value in samples) < 100:
        raise RuntimeError("No audible samples reached the virtual speaker monitor")


def main():
    global Q, SIGNED_IN, ACCOUNT_ATTEMPTED, TRACE_CLIPBOARD
    Q = QMP()
    accessibility = dbus.SessionBus().get_object("org.a11y.Bus", "/org/a11y/bus")
    accessibility.Set("org.a11y.Status", "IsEnabled", dbus.Boolean(True), dbus_interface="org.freedesktop.DBus.Properties")
    if Path("protocol-results.json").exists():
        REPORT["isolated_functional_checks"] = json.loads(Path("protocol-results.json").read_text())
    session = cmd(["loginctl", "show-user", "qa", "-p", "Display", "--value"])
    session_type = cmd(["loginctl", "show-session", session, "-p", "Type", "--value"])
    REPORT["environment"] = {
        "os": cmd(["cat", "/etc/fedora-release"]),
        "kernel": cmd(["uname", "-r"]),
        "versions": cmd(["rpm", "-q", "invid-desktop", "gnome-shell", "mutter", "xdg-desktop-portal-gnome", "pipewire"]),
        "selinux": cmd(["getenforce"]),
        "sessions": cmd(["loginctl", "list-sessions", "--no-legend"]),
        "wayland_socket": Path(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]).is_socket(),
        "logind_session_type": session_type,
        "app_display": os.environ.get("DISPLAY", "unset"),
    }
    if not REPORT["environment"]["wayland_socket"] or session_type != "wayland":
        raise RuntimeError("The desktop session is not Wayland")
    record("Fedora GNOME session with native Wayland socket", "PASS")
    test("Installed RPM payload integrity", lambda: cmd(["rpm", "-V", "invid-desktop"]))
    def virtual_audio():
        cmd(["pactl", "load-module", "module-null-sink", "sink_name=invid_test_speakers", "rate=48000"])
        cmd(["pactl", "set-default-sink", "invid_test_speakers"])
        cmd(["pactl", "load-module", "module-null-sink", "sink_name=invid_test_input", "rate=48000"])
        cmd(["pactl", "load-module", "module-remap-source", "master=invid_test_input.monitor", "source_name=invid_test_microphone"])
        cmd(["pactl", "set-default-source", "invid_test_microphone"])
        cmd(["pactl", "set-sink-mute", "@DEFAULT_SINK@", "0"])
        with wave.open("test-tone.wav", "wb") as tone:
            tone.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
            tone.writeframes(array.array("h", (int(9000 * math.sin(2 * math.pi * 440 * i / 48000)) for i in range(48000 * 5))).tobytes())
    test("PipeWire virtual microphone and speakers", virtual_audio)
    # A real GDM password login unlocks this user's fresh keyring through PAM.
    service = dbus.SessionBus().get_object("org.freedesktop.secrets", "/org/freedesktop/secrets")
    collection = service.ReadAlias("default", dbus_interface="org.freedesktop.Secret.Service")
    REPORT["keyring"] = {"has_default_collection": collection != "/"}
    if collection != "/":
        locked = dbus.SessionBus().get_object("org.freedesktop.secrets", collection).Get(
            "org.freedesktop.Secret.Collection", "Locked", dbus_interface="org.freedesktop.DBus.Properties")
        REPORT["keyring"]["locked"] = bool(locked)
    # GNOME's initial overview must not consume app keyboard input.
    Q.key("esc")
    launch()
    if not test("First launch exposes named setup controls", lambda: (find("Create profile", 40), find("Quit"))):
        Q.screenshot("setup-failure")
        REPORT["signed_out_accessibility"] = [{"role": n.getRoleName(), "name": n.name} for n in nodes(True)]
        REPORT["app_pid"] = APP.pid
        REPORT["accessible_applications"] = [{"name": app.name, "pid": app.get_process_id()}
                                             for app in pyatspi.Registry.getDesktop(0)]
        Path("report.json").write_text(json.dumps(REPORT, indent=2))
        return
    Q.screenshot("setup")
    if not test("Create a protected profile and show login", lambda: (click("Create profile"), find("Username or email", 40), find("Password"), find("Log in"))):
        Q.screenshot("profile-failure")
        REPORT["profile_failure_controls"] = [{"role": n.getRoleName(), "name": n.name} for n in nodes(True)]
        return
    Q.screenshot("login")

    def clipboard():
        focus("Username or email")
        sample = "Café 日本語 👋"
        # wl-copy's background owner must not retain the SSH command's pipes.
        def seed(value):
            subprocess.run(["wl-copy", "--", value], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        seed(sample)
        Q.key("ctrl", "v")
        Q.screenshot("clipboard-pasted")
        seed("clipboard sentinel")
        Q.key("ctrl", "a")
        Q.key("ctrl", "c")
        copied = cmd(["wl-paste", "--no-newline"])
        REPORT["synthetic_clipboard_copy"] = copied[:100]
        Q.screenshot("clipboard-copied")
        if copied != sample:
            raise RuntimeError("Clipboard copy did not preserve text")
        seed("clipboard sentinel")
        Q.key("ctrl", "x")
        if cmd(["wl-paste", "--no-newline"]) != sample:
            raise RuntimeError("Cut did not preserve Unicode text")
        seed("cut-check")
        Q.key("ctrl", "v")
        seed("clipboard sentinel")
        Q.key("ctrl", "a")
        Q.key("ctrl", "c")
        if cmd(["wl-paste", "--no-newline"]) != "cut-check":
            raise RuntimeError("Cut did not clear the field")
        Q.key("ctrl", "z")
        Q.key("ctrl", "z")
        seed("clipboard sentinel")
        Q.key("ctrl", "a")
        Q.key("ctrl", "c")
        if cmd(["wl-paste", "--no-newline"]) != sample:
            raise RuntimeError("Undo did not restore Unicode text")
        Q.key("ctrl", "a")
        Q.key("backspace")
    test("Wayland Unicode clipboard, cut, copy and undo", clipboard)

    def typed_clipboard():
        focus("Username or email")
        Q.key("ctrl", "a")
        Q.key("backspace")
        Q.text("ClipboardQA")
        Q.key("ctrl", "a")
        Q.key("ctrl", "c")
        copied = cmd(["wl-paste", "--no-newline"])
        REPORT["synthetic_typed_clipboard_copy"] = copied[:100]
        Q.screenshot("clipboard-typed")
        if copied != "ClipboardQA":
            raise RuntimeError("Copy of physically typed text failed")
        Q.key("backspace")
    test("Copy physically typed text to the Wayland clipboard", typed_clipboard)
    if TRACE_CLIPBOARD:
        # Protocol metadata only; tracing ends before any live credentials are typed.
        trace = Path("app-private.log").read_text(errors="replace")
        REPORT["clipboard_protocol"] = [line for line in trace.splitlines()
            if any(marker in line for marker in [".set_selection(", "wl_keyboard", "wl_data_source", "clipboard ownership"])]
        TRACE_CLIPBOARD = False
        restart("Username or email")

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
            click(name, role="page tab")
            if not find(name, role="page tab").getState().contains(pyatspi.STATE_SELECTED):
                raise RuntimeError(f"Settings tab did not become selected: {name}")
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

    def global_shortcuts():
        probe = Path("fedora-fixtures/bin/gnome_hotkey_probe").resolve()
        process = subprocess.Popen([str(probe)], env={**os.environ, "INVID_GNOME_QA": "1"},
                                   stdout=open("hotkeys.log", "w"), stderr=subprocess.STDOUT)
        try:
            time.sleep(4)
            Q.screenshot("hotkey-consent")
            REPORT["hotkey_consent_controls"] = [{"role": n.getRoleName(), "name": n.name} for n in nodes(True)]
            for label in ["Add", "Allow", "Enable", "Allow Shortcuts", "Save"]:
                try:
                    find(label, timeout=1, all_apps=True)
                    click(label, all_apps=True)
                    break
                except RuntimeError:
                    pass
            for _ in range(15):
                Q.key("ctrl", "shift", "f12")
                time.sleep(1)
                if process.poll() is not None:
                    break
            if process.wait(timeout=25):
                raise RuntimeError("Global shortcut probe did not receive press and release")
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            Q.key("esc")
            REPORT["hotkey_probe_log"] = Path("hotkeys.log").read_text(errors="replace")[-3000:]
    if Path("fedora-fixtures/bin/gnome_hotkey_probe").exists():
        test("GNOME global shortcut consent and background press/release", global_shortcuts)
    else:
        record("GNOME global shortcut consent and background press/release", "NOT_RUN", "Fixture unavailable")

    credentials = json.loads(Path(".qa-account.json").read_text())
    # Record only an unauthenticated reachability response, never account data.
    request = urllib.request.Request("https://invid.au/mobile/auth/login", data=b"{}",
                                     headers={"Content-Type": "application/json", "Accept": "application/json",
                                              "User-Agent": "", "Connection": "close"})
    try:
        response = urllib.request.urlopen(request, timeout=20)
    except urllib.error.HTTPError as error:
        response = error
    except Exception as error:
        REPORT["account_api_reachability"] = {"error": type(error).__name__}
    else:
        REPORT["account_api_reachability"] = {"status": response.status}
    if "response" in locals():
        REPORT["account_api_reachability"] = {"status": response.status,
            "headers": {name: response.headers[name] for name in ["server", "cf-mitigated", "cf-ray", "content-type"]
                        if name in response.headers}}
        response.close()
    if credentials["username"] and credentials["password"]:
        def login():
            global SIGNED_IN, ACCOUNT_ATTEMPTED
            Q.key("ctrl", "1")
            focus("Username or email")
            ACCOUNT_ATTEMPTED = True
            Q.key("ctrl", "a")
            Q.text(credentials["username"])
            focus("Password")
            Q.key("ctrl", "a")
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
            try:
                find("Search conversations", 45)
            except RuntimeError:
                allowed = {"Invalid credentials", "Enter your password.", "Enter your username or email.",
                           "Invid returned an unexpected response.", "Something went wrong. Try again.",
                           "Could not reach Invid. Check your connection and try again.",
                           "The protected account could not be opened. Unlock your keyring and try again."}
                errors = [node.name for node in nodes() if node.name in allowed]
                raise RuntimeError("Login failed: " + ("; ".join(errors) if errors else "expected inbox did not appear"))
            find("Friends")
            find("Account menu")
        if test("Live account login and inbox controls", login):
            test("All eight settings panels open", settings)
            Q.key("esc")
            def preferences():
                open_settings("Advanced")
                click("125%", role="radio button")
                click("Reduce motion")
                Q.key("esc")
                restart("Search conversations")
                open_settings("Advanced")
                if not find("125%", role="radio button").getState().contains(pyatspi.STATE_CHECKED):
                    raise RuntimeError("Interface size was not restored after restart")
                if not find("Reduce motion").getState().contains(pyatspi.STATE_CHECKED):
                    raise RuntimeError("Reduced motion was not restored after restart")
                click("100%", role="radio button")
                click("Reduce motion")
                click("Copy diagnostics")
                if not cmd(["wl-paste", "--no-newline"]).startswith("Invid desktop diagnostics"):
                    raise RuntimeError("Diagnostics were not copied")
                Q.key("esc")
            test("Remembered login, appearance persistence and diagnostics", preferences)
            Q.key("esc")
            def autostart():
                open_settings("Messages")
                label = "Open Invid Desktop when I sign in to my computer"
                click(label)
                entry = Path.home() / ".config/autostart/Invid Desktop.desktop"
                if not entry.exists() or "--hidden" not in entry.read_text():
                    raise RuntimeError("Autostart entry was not created")
                click(label)
                if entry.exists():
                    raise RuntimeError("Autostart entry was not removed")
                Q.key("esc")
            test("Autostart preference creates and removes desktop entry", autostart)
            Q.key("esc")
            def speakers():
                open_settings("Voice audio")
                audio_capture(lambda: click("Play test sound"))
                Q.key("esc")
            test("App test sound reaches PipeWire speakers", speakers)
            Q.key("esc")
            def microphone():
                open_settings("Voice audio")
                click("Continuous", role="radio button")
                click("Begin test")
                find("Stop test")
                player = None
                def play():
                    nonlocal player
                    player = subprocess.Popen(["paplay", "--device=invid_test_input", "test-tone.wav"])
                try:
                    audio_capture(play)
                finally:
                    if player is not None:
                        player.wait(timeout=10)
                    click("Stop test")
                    click("Voice activation", role="radio button")
                    Q.key("esc")
            test("App microphone test loops virtual input to output", microphone)
            Q.key("esc")
            def updates():
                open_settings("Advanced")
                click("Check for updates")
                find("Invid is up to date.", 40)
                Q.key("esc")
            test("Installed app checks the live update feed", updates)
            Q.key("esc")
            test("Live friends screen opens", lambda: click("Friends"))
            test("New message composer opens and cancels", lambda: (click("New message"), find("To"), find("First message"), click("Cancel")))
            def logout():
                global SIGNED_IN
                click("Account menu")
                click("Sign out")
                find("Username or email", 30)
                SIGNED_IN = False
            test("Sign out returns to login", logout)
            test("Signed-out state persists after restart", lambda: restart("Username or email"))
    else:
        record("Live account login", "BLOCKED", "No QA account secrets provided")
    for feature in ["Notification delivery, lock/unlock and suspend",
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
            try:
                APP.wait(timeout=10)
            except subprocess.TimeoutExpired:
                APP.kill()
                APP.wait()
        Path(".qa-account.json").unlink(missing_ok=True)
        print("Guest checks and cleanup completed", flush=True)
    sys.exit(1 if any(c["status"] == "FAIL" for c in REPORT["checks"]) else 0)
