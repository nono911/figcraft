"""Build and mount-test the Finder installer from the exact updater ZIP."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

import dmgbuild
from ds_store import DSStore

APP = "FigCraft Studio.app"
BASE = "FigCraft-Studio-macos-arm64"
POSITIONS = {APP: (158, 203), "Applications": (462, 203)}


def run(*args, cwd=None):
    subprocess.run(args, check=True, cwd=cwd)


def package(folder):
    archive = folder / (BASE + ".zip")
    image = folder / (BASE + ".dmg")
    checksum = image.with_suffix(".dmg.sha256")
    if image.exists() or checksum.exists():
        raise FileExistsError("Use a fresh output directory for the installer")
    run("shasum", "-a", "256", "-c", archive.name + ".sha256", cwd=folder)
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        work = Path(tmp)
        app = work / APP
        run("ditto", "-x", "-k", archive, work)
        run("codesign", "--verify", "--deep", "--strict", app)
        run("swift", Path(__file__).with_name("dmg-background.swift"), work / "background")
        staged = work / image.name
        dmgbuild.build_dmg(str(staged), "FigCraft Studio", settings={
            "format": "UDZO",
            "files": [str(app)],
            "icon": str(app / "Contents/Resources/FigCraft.icns"),
            "symlinks": {"Applications": "/Applications"},
            "background": str(work / "background.png"),
            "window_rect": ((160, 130), (620, 354)),
            "icon_size": 108,
            "text_size": 13,
            "icon_locations": POSITIONS,
        })
        run("hdiutil", "verify", staged)
        mount = work / "mounted"
        mount.mkdir()
        run("hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount, staged)
        try:
            if os.readlink(mount / "Applications") != "/Applications" or not (mount / ".DS_Store").is_file():
                raise ValueError("Missing Finder layout or incorrect Applications shortcut")
            with DSStore.open(str(mount / ".DS_Store"), "r") as store:
                for item, pos in POSITIONS.items():
                    if tuple(store[item]["Iloc"]) != pos:
                        raise ValueError(f"Incorrect Finder position for {item}")
                if store["."]["icvp"]["backgroundType"] != 2:
                    raise ValueError("Missing installer background")
            run("codesign", "--verify", "--deep", "--strict", mount / APP)
            run("diff", "-qr", app, mount / APP)
        finally:
            run("hdiutil", "detach", mount)
        with staged.open("rb") as stream:
            sha = hashlib.file_digest(stream, "sha256").hexdigest()
        staged.rename(image)
        checksum.write_text(f"{sha}  {image.name}\n")
        run("shasum", "-a", "256", "-c", checksum.name, cwd=folder)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="Directory containing the release ZIP and SHA-256 file")
    package(parser.parse_args().folder.resolve())
