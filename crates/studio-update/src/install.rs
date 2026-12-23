//! Local macOS bundle installation and rollback. The caller must stop the studio
//! before invoking these operations.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use semver::Version;
use sha2::{Digest, Sha256};

const BUNDLE: &str = "FigCraft Studio.app";
const EXECUTABLE: &str = "Contents/MacOS/FigCraftStudio";
const CLI: &str = "Contents/MacOS/figcraft-cli";

fn io_error(error: io::Error) -> String {
    error.to_string()
}

fn adjacent(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    target.with_file_name(name)
}

fn backup(target: &Path) -> PathBuf {
    adjacent(target, ".previous")
}

pub fn has_backup(target: &Path) -> bool {
    fs::symlink_metadata(backup(target)).is_ok_and(|meta| meta.is_dir())
}

// Keep the advisory lock on a stable inode across the directory exchange. A crashed
// helper cannot leave a permanent lock. Never remove a file another process may hold.
fn lock(target: &Path) -> Result<File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().ok_or("Missing app name")?);
    name.push(".update-lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(target.with_file_name(name))
        .map_err(io_error)?;
    file.try_lock().map_err(|e| format!("Unable to lock Studio for update: {e}"))?;
    Ok(file)
}

fn target_path(target: &Path) -> Result<PathBuf, String> {
    if target.extension().is_none_or(|ext| ext != "app") {
        return Err("Update target must be an existing .app bundle".into());
    }
    let metadata = fs::symlink_metadata(target).map_err(io_error)?;
    if !metadata.is_dir() {
        return Err("Update target must be a real directory".into());
    }
    target.canonicalize().map_err(io_error)
}

fn run(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(io_error)?;
    if !output.status.success() {
        return Err(format!("{:?} failed: {}", command.get_program(), String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(output.stdout)
}

fn ensure_stopped(target: &Path) -> Result<(), String> {
    let output = run(Command::new("/bin/ps").args(["-ax", "-o", "comm="]))?;
    let executable = target.join(EXECUTABLE);
    let executable = executable.to_string_lossy();
    if String::from_utf8_lossy(&output).lines().any(|line| line.trim() == executable) {
        return Err("Close FigCraft Studio before changing its app bundle".into());
    }
    Ok(())
}

pub fn apply(target: &Path, archive: &Path, sha256: &str, version: &str) -> Result<(), String> {
    let target = target_path(target)?;
    let _lock = lock(&target)?;
    ensure_stopped(&target)?;
    let current = bundle_version(&target)?;
    verify_signature(&target)?;
    let requested = parse_version(version)?;
    if requested <= parse_version(&current)? {
        return Err(format!("Version {version} is not an upgrade from {current}"));
    }
    let parent = target.parent().ok_or("App has no parent directory")?;
    let work = tempfile::tempdir_in(parent).map_err(io_error)?;
    let private_archive = work.path().join("release.zip");
    let meta = fs::symlink_metadata(archive).map_err(io_error)?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 * 1024 {
        return Err("Invalid Studio archive file".into());
    }
    fs::copy(archive, &private_archive).map_err(io_error)?;
    verify_hash(&private_archive, sha256)?;
    let staged = work.path().join(BUNDLE);
    extract(&private_archive, work.path())?;
    verify_signature(&staged)?;
    validate_executable(&staged, "Contents/MacOS/studio-update")?;
    if bundle_version(&staged)? != version {
        return Err("Release bundle version does not match the selected version".into());
    }
    ensure_stopped(&target)?;
    replace(&target, &staged, work)
}

pub fn rollback(target: &Path) -> Result<(), String> {
    let target = target_path(target)?;
    let _lock = lock(&target)?;
    ensure_stopped(&target)?;
    let previous = backup(&target);
    if !has_backup(&target) {
        return Err("No previous Studio bundle is available".into());
    }
    verify_signature(&previous)?;
    bundle_version(&previous)?;
    bundle_version(&target)?;
    ensure_stopped(&target)?;
    exchange(&target, &previous)
}

fn parse_version(version: &str) -> Result<Version, String> {
    Version::parse(version).map_err(|err| format!("Invalid Studio version {version}: {err}"))
}

fn plist_value(bundle: &Path, key: &str) -> Result<String, String> {
    let value = run(Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(bundle.join("Contents/Info.plist")))?;
    String::from_utf8(value).map(|text| text.trim().to_owned()).map_err(|err| err.to_string())
}

pub fn version(target: &Path) -> Result<String, String> {
    bundle_version(&target_path(target)?)
}

fn bundle_version(bundle: &Path) -> Result<String, String> {
    if plist_value(bundle, "CFBundleIdentifier")? != "local.figcraft.studio" || plist_value(bundle, "CFBundleExecutable")? != "FigCraftStudio" {
        return Err("Bundle is not FigCraft Studio".into());
    }
    for executable in [EXECUTABLE, CLI] {
        validate_executable(bundle, executable)?;
    }
    let version = plist_value(bundle, "FigCraftVersion")?;
    parse_version(&version)?;
    Ok(version)
}

fn validate_executable(bundle: &Path, executable: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(bundle.join(executable)).map_err(io_error)?;
    if !meta.is_file() || !is_executable(&meta) {
        return Err(format!("Missing executable in Studio bundle: {executable}"));
    }
    Ok(())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    false
}

fn verify_signature(bundle: &Path) -> Result<(), String> {
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(bundle))?;
    Ok(())
}

fn verify_hash(path: &Path, expected: &str) -> Result<(), String> {
    let mut file = File::open(path).map_err(io_error)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher).map_err(io_error)?;
    let actual = format!("{:x}", hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("Update archive SHA-256 does not match the release checksum".into());
    }
    Ok(())
}

fn safe_path(name: &str) -> Result<PathBuf, String> {
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    let mut parts = trimmed.split('/');
    if parts.next() != Some(BUNDLE) || parts.any(|part| part.is_empty() || part == "." || part == ".." || part.contains(['\\', '\0', ':'])) {
        return Err(format!("Unsafe archive entry: {name}"));
    }
    Ok(PathBuf::from(trimmed))
}

fn safe_link(path: &Path, value: &str) -> Result<(), String> {
    if value.is_empty() || value.contains(['\\', '\0', ':']) {
        return Err("Invalid archive symlink target".into());
    }
    let mut depth = path.components().count() - 1;
    for component in Path::new(value).components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => (),
            Component::ParentDir if depth > 1 => depth -= 1,
            _ => return Err(format!("Symlink {} escapes the app bundle", path.display())),
        }
    }
    Ok(())
}

fn extract(archive: &Path, destination: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(File::open(archive).map_err(io_error)?).map_err(|err| err.to_string())?;
    if zip.len() > 60_000 {
        return Err("Studio archive contains too many entries".into());
    }
    let mut remaining = 3_u64 * 1024 * 1024 * 1024;
    let mut names = HashSet::new();
    let mut links = Vec::new();
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).map_err(|err| err.to_string())?;
        let size = file.size();
        remaining = remaining.checked_sub(size).ok_or("Unpacked Studio archive exceeds the size limit")?;
        let path = safe_path(&file.name().map_err(|err| err.to_string())?)?;
        if !names.insert(path.clone()) {
            return Err(format!("Duplicate archive entry: {}", path.display()));
        }
        let dest = destination.join(&path);
        if path == Path::new(BUNDLE) && !file.is_dir() {
            return Err("Archive bundle root must be a directory".into());
        }
        if file.is_symlink() {
            let mut value = String::new();
            (&mut file).take(4097).read_to_string(&mut value).map_err(io_error)?;
            if value.len() > 4096 {
                return Err("Archive symlink target is too long".into());
            }
            safe_link(&path, &value)?;
            let parent = dest.parent().ok_or("Invalid symlink path")?;
            fs::create_dir_all(parent).map_err(io_error)?;
            links.push((dest, value));
        } else if file.is_dir() {
            fs::create_dir_all(dest).map_err(io_error)?;
        } else {
            let mode = file.unix_mode().unwrap_or(0o644);
            if !matches!(mode & 0o170000, 0 | 0o100000) {
                return Err(format!("Unsupported archive entry: {}", path.display()));
            }
            let parent = dest.parent().ok_or("Invalid archive path")?;
            fs::create_dir_all(parent).map_err(io_error)?;
            let mut out = OpenOptions::new().write(true).create_new(true).open(&dest).map_err(io_error)?;
            if io::copy(&mut file.take(size + 1), &mut out).map_err(io_error)? != size {
                return Err("Unpacked file size differs from archive metadata".into());
            }
            set_file_mode(&dest, mode)?;
        }
    }
    // Materialize links only after regular entries, so no archive write can
    // follow a symlink. Canonicalize every link once all have been created.
    for (path, value) in &links {
        create_link(path, value)?;
    }
    let root = destination.join(BUNDLE).canonicalize().map_err(io_error)?;
    for (path, _) in links {
        if !path.canonicalize().map_err(io_error)?.starts_with(&root) {
            return Err("Archive symlink resolves outside the app bundle".into());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777)).map_err(io_error)
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Err("Studio installation requires macOS".into())
}

#[cfg(unix)]
fn create_link(path: &Path, value: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("Invalid symlink path")?;
    // All ancestors must be actual directories. In particular a preceding
    // symlink may not become an ancestor of a later entry.
    if parent.canonicalize().map_err(io_error)? != parent {
        return Err("Archive symlink has a symlink ancestor".into());
    }
    std::os::unix::fs::symlink(value, path).map_err(io_error)
}

#[cfg(not(unix))]
fn create_link(_path: &Path, _value: &str) -> Result<(), String> {
    Err("Studio installation requires macOS".into())
}

// RENAME_SWAP exchanges two directory names in one kernel operation. At every
// point, even across an interruption, the app path points at a complete bundle.
fn exchange(target: &Path, previous: &Path) -> Result<(), String> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, target, CWD, previous, RenameFlags::EXCHANGE)
        .map_err(|e| format!("This volume could not atomically exchange Studio bundles: {e}"))
}

fn replace(target: &Path, staged: &Path, work: tempfile::TempDir) -> Result<(), String> {
    let previous = backup(target);
    let older = work.path().join("older.app");
    let had_previous = fs::symlink_metadata(&previous).is_ok();
    if had_previous {
        if !has_backup(target) {
            return Err("Previous bundle path is not a directory".into());
        }
        bundle_version(&previous)?;
        verify_signature(&previous)?;
        fs::rename(&previous, &older).map_err(io_error)?;
    }
    let result = fs::rename(staged, &previous).map_err(io_error).and_then(|()| {
        let swapped = ensure_stopped(target).and_then(|()| exchange(target, &previous));
        if swapped.is_err() {
            fs::rename(&previous, staged).map_err(io_error)?;
        }
        swapped
    });
    if let Err(error) = result {
        if had_previous && fs::rename(&older, &previous).is_err() {
            return Err(format!("{error}. Recovery files retained at {}", work.keep().display()));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BUNDLE, safe_link, safe_path, verify_hash};
    use std::fs;
    use std::path::Path;

    #[test]
    fn rejects_archive_traversal_and_external_links() {
        for name in ["/FigCraft Studio.app/Contents", "FigCraft Studio.app/../outside", "FigCraft Studio.app/Contents//file", "other.app/file"] {
            assert!(safe_path(name).is_err(), "{name}");
        }
        let path = Path::new(BUNDLE).join("Contents/node_modules/.bin/vite");
        assert!(safe_link(&path, "../vite/bin/vite.js").is_ok());
        assert!(safe_link(&path, "../../../../etc/passwd").is_err());
        assert!(safe_link(&path, "/etc/passwd").is_err());
    }

    #[test]
    fn lock_excludes_a_second_helper_and_releases_on_drop() {
        let work = tempfile::tempdir().unwrap();
        let target = work.path().join(BUNDLE);
        let held = super::lock(&target).unwrap();
        assert!(super::lock(&target).is_err());
        drop(held);
        assert!(super::lock(&target).is_ok());
    }

    #[test]
    fn verifies_exact_archive_bytes() {
        let work = tempfile::tempdir().unwrap();
        let path = work.path().join("archive");
        fs::write(&path, b"abc").unwrap();
        assert!(verify_hash(&path, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_ok());
        fs::write(&path, b"abcd").unwrap();
        assert!(verify_hash(&path, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").is_err());
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn signed_ditto_update_and_rollback() {
        use super::{CLI, EXECUTABLE, apply, has_backup, rollback, run, version};
        use sha2::{Digest, Sha256};
        use std::process::Command;

        fn bundle(path: &Path, version: &str, updater: bool) {
            fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>local.figcraft.studio</string>
                <key>CFBundleExecutable</key><string>FigCraftStudio</string>
                <key>CFBundlePackageType</key><string>APPL</string>
                <key>FigCraftVersion</key><string>{version}</string>
                </dict></plist>"#
            );
            fs::write(path.join("Contents/Info.plist"), plist).unwrap();
            for executable in [EXECUTABLE, CLI] {
                fs::copy("/usr/bin/true", path.join(executable)).unwrap();
            }
            if updater {
                fs::copy("/usr/bin/true", path.join("Contents/MacOS/studio-update")).unwrap();
                fs::create_dir_all(path.join("Contents/Resources/node_modules/.bin")).unwrap();
                fs::write(path.join("Contents/Resources/node_modules/module"), b"fixture").unwrap();
                std::os::unix::fs::symlink("../module", path.join("Contents/Resources/node_modules/.bin/module")).unwrap();
            }
            run(Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(path)).unwrap();
        }
        let work = tempfile::tempdir().unwrap();
        let target = work.path().join("Test Studio.app");
        let source = work.path().join(BUNDLE);
        let archive = work.path().join("release.zip");
        bundle(&target, "0.21.0-live14.1", false);
        bundle(&source, "0.21.0-live15.1", true);
        run(Command::new("/usr/bin/ditto").args(["-c", "-k", "--keepParent", "--norsrc"]).arg(&source).arg(&archive)).unwrap();
        let digest = format!("{:x}", Sha256::digest(fs::read(&archive).unwrap()));
        assert!(apply(&target, &archive, &digest, "0.21.0-live14.1").is_err());
        assert!(apply(&target, &archive, &digest, "0.21.0-live15.2").is_err());
        assert_eq!(version(&target).unwrap(), "0.21.0-live14.1");
        assert!(!has_backup(&target));
        let unrelated = super::backup(&target);
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("keep.txt"), b"keep").unwrap();
        assert!(apply(&target, &archive, &digest, "0.21.0-live15.1").is_err());
        assert_eq!(fs::read(unrelated.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(version(&target).unwrap(), "0.21.0-live14.1");
        fs::remove_dir_all(unrelated).unwrap();
        apply(&target, &archive, &digest, "0.21.0-live15.1").unwrap();
        assert_eq!(version(&target).unwrap(), "0.21.0-live15.1");
        assert!(has_backup(&target));
        assert_eq!(fs::read(target.join("Contents/Resources/node_modules/.bin/module")).unwrap(), b"fixture");
        rollback(&target).unwrap();
        assert_eq!(version(&target).unwrap(), "0.21.0-live14.1");
        rollback(&target).unwrap();
        assert_eq!(version(&target).unwrap(), "0.21.0-live15.1");
    }
}
