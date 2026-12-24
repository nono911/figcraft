"""Publish a Studio tag without replacing any release or uploaded asset."""
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tempfile
from zipfile import ZipFile

REPO = "nono911/figcraft"
ARCHIVE = "FigCraft-Studio-macos-arm64.zip"
CHECKSUM = ARCHIVE + ".sha256"
DMG = "FigCraft-Studio-macos-arm64.dmg"
FILES = (ARCHIVE, DMG)
TAG = re.compile(r"v(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}(?:-beta\.(?:0|[1-9][0-9]*))?")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True, env={**os.environ, "GH_REPO": REPO})


def api(path):
    return json.loads(gh("api", f"repos/{REPO}/{path}"))


def release(tag):
    # Only absence permits creation. Never treat authentication or API errors as absence.
    try:
        return api(f"releases/tags/{tag}")
    except subprocess.CalledProcessError as exc:
        try:
            error = json.loads(exc.stdout)
        except (TypeError, ValueError):
            raise exc
        if str(error.get("status")) == "404":
            return None
        raise


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def checksum(sha, name):
    return f"{sha}  {name}\n".encode()


def verify_zip(path, tag, commit):
    with ZipFile(path) as bundle:
        info = bundle.getinfo("FigCraft Studio.app/Contents/Info.plist")
        require(info.file_size <= 1024 * 1024, "Unexpected Info.plist size")
        plist = plistlib.loads(bundle.read(info))
    require(plist.get("CFBundleIdentifier") == "local.figcraft.studio", "Wrong Studio bundle")
    require(plist.get("FigCraftVersion") == tag[1:], "Studio version differs from tag")
    require(plist.get("FigCraftBuildCommit") == commit, "Studio commit differs from tag")


def verify_asset(path, asset):
    require(asset["state"] == "uploaded" and asset["size"] == path.stat().st_size, f"Incomplete {path.name}")
    sha = digest(path)
    require(asset.get("digest") == "sha256:" + sha, f"GitHub digest mismatch for {path.name}")
    return sha


def verify_dmg(path):
    # The macOS job already mounted the image and compared its bundle with the ZIP.
    # On Linux, reject a different file type before uploading any asset.
    require(path.stat().st_size >= 512, "Truncated disk image")
    with path.open("rb") as stream:
        stream.seek(-512, os.SEEK_END)
        require(stream.read(4) == b"koly", "Invalid UDIF disk image")


def reconcile(entry, tag, commit, staged, temp):
    """Keep published assets and derive missing checksums from the shipped bytes."""
    require(entry["tag_name"] == tag and not entry["draft"], "Unexpected release or unpublished draft")
    require(entry["prerelease"] == ("-beta." in tag), "Wrong release channel")
    assets = {a["name"]: a for a in entry["assets"]}
    missing, hashes = [], {}

    def download(name):
        gh("release", "download", tag, "--pattern", name, "--dir", str(temp))
        return verify_asset(temp / name, assets[name])

    for name in FILES:
        if name in assets:
            hashes[name] = download(name)
            if name == ARCHIVE:
                verify_zip(temp / name, tag, commit)
            else:
                verify_dmg(temp / name)
        else:
            require((staged / name).is_file(), f"Rebuild the tag to supply {name}")
            hashes[name] = digest(staged / name)
            missing.append(staged / name)
        sidecar = name + ".sha256"
        data = checksum(hashes[name], name)
        if sidecar in assets:
            download(sidecar)
            require((temp / sidecar).read_bytes() == data, f"Existing checksum conflicts with {name}")
        else:
            (temp / sidecar).write_bytes(data)
            missing.append(temp / sidecar)
    if DMG not in assets and ARCHIVE in assets:
        require(hashes[ARCHIVE] == digest(staged / ARCHIVE), "Package the DMG from the published ZIP")
    if ARCHIVE not in assets and CHECKSUM not in assets and DMG in assets:
        image = staged / DMG
        require(image.is_file() and hashes[DMG] == digest(image), "Cannot pair a rebuilt ZIP with an unrelated DMG")
    return missing, hashes


def publish(staged, tag, commit):
    require(TAG.fullmatch(tag) and re.fullmatch("[a-f0-9]{40}", commit), "Invalid tag or source commit")
    require(api(f"commits/refs/tags/{tag}")["sha"] == commit, "The remote tag moved during the build")
    verify_zip(staged / ARCHIVE, tag, commit)
    entry = release(tag)
    built = {}
    files = []
    for name in FILES:
        asset, sidecar = staged / name, staged / (name + ".sha256")
        if name == DMG and entry and not asset.exists() and not sidecar.exists():
            # A legacy ZIP-only artifact may recheck an already published installer.
            continue
        require(asset.is_file() and sidecar.is_file(), f"Missing build artifact or checksum for {name}")
        if name == DMG:
            verify_dmg(asset)
        built[name] = digest(asset)
        require(sidecar.read_bytes() == checksum(built[name], name), f"Invalid checksum for {name}")
        files.extend([str(asset), str(sidecar)])
    if entry is None:
        flags = ["--prerelease"] if "-beta." in tag else []
        gh("release", "create", tag, *files,
           "--verify-tag", "--generate-notes", "--title", f"FigCraft Studio {tag}",
           "--notes", "Open the DMG and drag FigCraft Studio to Applications on an Apple Silicon Mac. "
           "The ZIP supports automatic updates. The app is ad-hoc signed without Apple notarization. "
           "Verify the supplied SHA-256 checksums before installing.", *flags)
        outcome = "Created release"
        expected = built
    else:
        with tempfile.TemporaryDirectory() as folder:
            missing, expected = reconcile(entry, tag, commit, staged, Path(folder))
            if not missing:
                return f"Verified existing release {tag}. No changes. Published SHA-256 {expected}. Rebuild SHA-256 {built}."
            gh("release", "upload", tag, *map(str, missing))
            outcome = "Added " + ", ".join(p.name for p in missing)
    final = release(tag)
    require(final and (entry is None or final["id"] == entry["id"]), "Release changed during publication")
    with tempfile.TemporaryDirectory() as folder:
        missing, actual = reconcile(final, tag, commit, staged, Path(folder))
        require(not missing and actual == expected, "Post-publish verification failed")
    return f"{outcome} for {tag}. Verified SHA-256 {actual}."


if __name__ == "__main__":
    result = publish(Path(sys.argv[1]), sys.argv[2], sys.argv[3])
    print(result)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
            print(result, file=summary)
