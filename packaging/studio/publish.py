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


def checksum(sha):
    return f"{sha}  {ARCHIVE}\n".encode()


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


def reconcile(entry, tag, commit, staged, temp):
    """Return only absent files. An already shipped ZIP wins over a fresh re-sign."""
    require(entry["tag_name"] == tag and not entry["draft"], "Unexpected release or unpublished draft")
    require(entry["prerelease"] == ("-beta." in tag), "Wrong release channel")
    assets = {a["name"]: a for a in entry["assets"]}
    missing = []
    if ARCHIVE in assets:
        current = temp / ARCHIVE
        gh("release", "download", tag, "--pattern", ARCHIVE, "--dir", str(temp))
        sha = verify_asset(current, assets[ARCHIVE])
        verify_zip(current, tag, commit)
    else:
        missing.append(staged / ARCHIVE)
        sha = digest(staged / ARCHIVE)
    if CHECKSUM in assets:
        gh("release", "download", tag, "--pattern", CHECKSUM, "--dir", str(temp))
        verify_asset(temp / CHECKSUM, assets[CHECKSUM])
        require((temp / CHECKSUM).read_bytes() == checksum(sha), "Existing checksum conflicts with ZIP")
    else:
        # A rebuild can have different bytes. Signpost the actual published ZIP.
        (temp / CHECKSUM).write_bytes(checksum(sha))
        missing.append(temp / CHECKSUM)
    return missing, sha


def publish(staged, tag, commit):
    require(TAG.fullmatch(tag) and re.fullmatch("[a-f0-9]{40}", commit), "Invalid tag or source commit")
    require(api(f"commits/refs/tags/{tag}")["sha"] == commit, "The remote tag moved during the build")
    verify_zip(staged / ARCHIVE, tag, commit)
    built = digest(staged / ARCHIVE)
    require((staged / CHECKSUM).read_bytes() == checksum(built), "Build artifact checksum mismatch")
    entry = release(tag)
    if entry is None:
        flags = ["--prerelease"] if "-beta." in tag else []
        gh("release", "create", tag, str(staged / ARCHIVE), str(staged / CHECKSUM),
           "--verify-tag", "--generate-notes", "--title", f"FigCraft Studio {tag}",
           "--notes", "Apple Silicon macOS build, ad-hoc signed. Verify the supplied SHA-256 checksum before installing.", *flags)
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
