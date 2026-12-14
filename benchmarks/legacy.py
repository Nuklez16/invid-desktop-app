"""Offline Linux desktop probe. Only use inside a fresh Xvfb and network namespace."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time

from PIL import ImageGrab


def processes(pid):
    found = {pid}
    for task in Path(f"/proc/{pid}/task").glob("*"):
        try:
            for child in (task / "children").read_text().split():
                found.update(processes(int(child)))
        except FileNotFoundError:
            continue
    return found


def sample(pid):
    proc = Path("/proc") / str(pid)
    ticks = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    mem = {line.split(":")[0]: int(line.split()[1])
           for line in (proc / "smaps_rollup").read_text().splitlines()[1:]}
    return (int(ticks[11]) + int(ticks[12]), mem["Rss"],
            mem["Private_Clean"] + mem["Private_Dirty"])


def measure(app):
    begin = time.monotonic()
    with subprocess.Popen([app], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as client:
        try:
            while True:
                if client.poll() is not None or time.monotonic() - begin > 15:
                    raise RuntimeError("offline update prompt missing")
                red, green, blue = ImageGrab.grab(xdisplay="").getpixel((550, 495))[:3]
                if red > 200 and green < 70 and blue < 100:
                    break
                time.sleep(.02)
            startup = time.monotonic() - begin
            subprocess.run(["xdotool", "mousemove", "640", "542", "click", "1"], check=True)
            time.sleep(3)
            ImageGrab.grab(xdisplay="").save(Path.home() / "signed-out.png")
            pids = processes(client.pid)
            start = time.monotonic()
            before = sum(sample(pid)[0] for pid in pids)
            time.sleep(10)
            if pids != processes(client.pid):
                raise RuntimeError("process tree changed")
            ticks, rss, private = map(sum, zip(*(sample(pid) for pid in pids)))
            duration = time.monotonic() - start
            return dict(offline_prompt_ms=round(startup*1000, 2),
                        processes=sorted(Path(f"/proc/{pid}/comm").read_text().strip() for pid in pids),
                        rss_KiB=rss, private_KiB=private,
                        idle_one_core_pct=round(100*(ticks-before)/duration/os.sysconf("SC_CLK_TCK"), 3))
        finally:
            client.terminate()
            try:
                client.wait(timeout=5)
            except subprocess.TimeoutExpired:
                client.kill()


if __name__ == "__main__":
    if os.geteuid() == 0 or [name for _,name in socket.if_nameindex()] != ["lo"]:
        raise SystemExit("Use an unprivileged disposable profile and loopback namespace")
    print(json.dumps([measure(sys.argv[1]) for _ in range(4)], indent=2))
