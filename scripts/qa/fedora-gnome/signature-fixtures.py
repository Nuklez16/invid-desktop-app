#!/usr/bin/env python3
"""Copy disposable Tauri-signed test fixtures; no production key is involved."""
import os
from pathlib import Path
import shutil

os.umask(0o077)
shutil.copytree(Path(__file__).resolve().parent / "fixtures", Path(os.environ["INVID_TEST_BUNDLES"]))
