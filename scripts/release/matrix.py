"""The same nine installed-upgrade checks for Actions and the release host."""
import json
from fixture import PREVIOUS


def combinations():
    return [{"from": old, "target": {"os": os, "kind": kind}}
            for old in ("1.0.0", PREVIOUS)
            for os, kind in [("windows-2025", "windows"), ("windows-2022", "windows"),
                             ("ubuntu-24.04", "deb"), ("ubuntu-24.04", "rpm"),
                             ("ubuntu-24.04", "appimage")]
            if (old, os) != ("1.0.0", "windows-2025")]


if __name__ == "__main__":
    print("matrix=" + json.dumps({"include": combinations()}, separators=(",", ":")))
