"""Build the published updater inventory from the two verified portable packages."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tarfile
import zipfile


def inventory(path):
    data = path.read_bytes()
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as z:
            if z.namelist() != ["rtmp-check.exe"]:
                raise ValueError("Unexpected ZIP contents")
            binary = z.read("rtmp-check.exe")
    else:
        with tarfile.open(path, "r:gz") as t:
            if t.getnames() != ["rtmp-check"] or not t.getmember("rtmp-check").isfile():
                raise ValueError("Unexpected TAR contents")
            binary = t.extractfile("rtmp-check").read()
    if not 0 < len(data) <= 64 * 1024**2 or not 0 < len(binary) <= 128 * 1024**2:
        raise ValueError("Unexpected update size")
    return dict(name=path.name, size=len(data), sha256=hashlib.sha256(data).hexdigest(),
                exe_size=len(binary), exe_sha256=hashlib.sha256(binary).hexdigest())


if __name__ == "__main__":
    root, tag, channel = sys.argv[1:]
    assets = Path(root)
    release = dict(tag=tag, build=os.environ["GITHUB_RUN_ID"], channel=channel,
                   files=[inventory(assets / f"rtmp-check-{name}") for name in
                          ("linux-x86_64.tar.gz", "windows-x86_64.zip")])
    (assets / "updates.json").write_text(json.dumps(release, indent=2) + "\n")
