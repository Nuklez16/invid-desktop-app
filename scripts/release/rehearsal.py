"""Resolve installed-upgrade inputs from the same metadata as the fixture."""
import argparse
import json

from fixture import PACKAGES, PREVIOUS, VERSION


def plan(kind, source):
    if kind not in PACKAGES:
        raise ValueError(f"Unknown package kind: {kind}")
    if source not in ("1.0.0", PREVIOUS):
        raise ValueError(f"Expected 1.0.0 or {PREVIOUS}, got {source}")
    name = PACKAGES[kind][0].format(PREVIOUS)
    return {
        "version": VERSION,
        "previous": PREVIOUS,
        "previous_name": name,
        "previous_url": f"https://github.com/Nuklez16/invid-desktop-app/releases/download/v{PREVIOUS}/{name}",
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=PACKAGES)
    parser.add_argument("source")
    parser.add_argument("--lines", action="store_true")
    args = parser.parse_args()
    try:
        result = plan(args.kind, args.source)
    except ValueError as error:
        parser.error(str(error))
    print("\n".join(result.values()) if args.lines else json.dumps(result))
