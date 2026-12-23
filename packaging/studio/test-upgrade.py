"""Exercise a real local Studio release against an isolated copy of a signed older Mac bundle."""
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile


def run(*args, success=True):
    result = subprocess.run(args, capture_output=True, text=True, timeout=180)
    if (result.returncode == 0) != success:
        raise RuntimeError(f"{args[0]} returned {result.returncode}: {result.stderr}")
    return (result.stdout if success else result.stderr).strip()


def version(app):
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
    with (app / "Contents/Info.plist").open("rb") as stream:
        return plistlib.load(stream)["FigCraftVersion"]


def digest(archive):
    value = hashlib.sha256()
    with archive.open("rb") as stream:
        for data in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(data)
    return value.hexdigest()


def crash_recovery(root, helper):
    # The source is a valid signed app whose entry point immediately returns failure.
    # A previous app with a successful entry point can be restored without launching a GUI.
    def fixture(app, tag, program):
        binary = app / "Contents/MacOS"
        binary.mkdir(parents=True)
        with (app / "Contents/Info.plist").open("wb") as stream:
            plistlib.dump(dict(CFBundleExecutable="FigCraftStudio", CFBundlePackageType="APPL",
                               CFBundleIdentifier="local.figcraft.studio", FigCraftVersion=tag), stream)
        for name in ("figcraft-cli", "studio-update", "FigCraftStudio"):
            shutil.copy("/usr/bin/" + (program if name == "FigCraftStudio" else "true"), binary / name)
        run("/usr/bin/codesign", "--force", "--deep", "--sign", "-", app)

    app = root / "Crash trial.app"
    source = root / "FigCraft Studio.app"
    fixture(app, "1.0.0", "true")
    fixture(source, "1.0.1", "false")
    archive = root / "bad-launch.zip"
    run("/usr/bin/ditto", "-c", "-k", "--keepParent", "--norsrc", source, archive)
    ended = subprocess.Popen(["/usr/bin/true"])
    ended.wait()
    message = run(helper, "after-exit", app, root, str(ended.pid), "1.0.0", "restart",
                  archive, digest(archive), "1.0.1", success=False)
    assert "Restored the previous version" in message and version(app) == "1.0.0", message
    print("PASS automatic recovery from early launch failure")


def test(old, release, root):
    name = "FigCraft Studio.app"
    helper = release / name / "Contents/MacOS/studio-update"
    new = version(release / name)
    original = version(old)
    archive = release / "FigCraft-Studio-macos-arm64.zip"
    sha = digest(archive)
    assert sha == archive.with_suffix(".zip.sha256").read_text().split()[0]
    target = root / "Upgrade trial.app"
    previous = target.with_name(target.name + ".previous")
    run("/usr/bin/ditto", old, target)
    original_binary = digest(target / "Contents/MacOS/FigCraftStudio")
    assert "SHA-256" in run(helper, "install-local", target, archive, "0"*64, new, success=False)
    assert version(target) == original and not previous.exists()
    print("PASS rejected corrupted checksum before replacement")
    run(helper, "install-local", target, archive, sha, new)
    assert version(target) == new and version(previous) == original
    for name, expected in (("FigCraftStudio", "FigCraft"), ("figcraft-cli", "figcraft-cli")):
        assert run(target / "Contents/MacOS" / name, "--version") == f"{expected} {new}"
    print(f"PASS {original} -> {new} and CLI version, signatures and backup")
    assert "not an upgrade" in run(helper, "install-local", target, archive, sha, new, success=False)
    run(helper, "rollback", target)
    assert version(target) == original and digest(target / "Contents/MacOS/FigCraftStudio") == original_binary
    assert version(old) == original
    print(f"PASS refused repeated version and restored original executable {original}")
    crash_recovery(root, helper)


if __name__ == "__main__":
    if len(sys.argv) != 3 or not __debug__:
        raise SystemExit("Usage: python3 test-upgrade.py OLD_STUDIO.app RELEASE_DIRECTORY")
    with tempfile.TemporaryDirectory(prefix="studio-upgrade-") as tmp:
        os.environ["FIGCRAFT_CONFIG_DIR"] = str(Path(tmp) / "config")
        test(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(tmp))
