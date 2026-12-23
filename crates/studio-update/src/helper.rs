use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use studio_update::{feed, install};

const USAGE: &str = "studio-update check|upgrade|rollback APP or studio-update install-local APP ARCHIVE SHA256 VERSION";

fn wait_for_exit(pid: &str) -> Result<(), String> {
    let pid = pid.parse::<u32>().map_err(|e| e.to_string())?;
    if pid <= 1 {
        return Err("Invalid Studio process".into());
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        let status = Command::new("/bin/ps").args(["-p", &pid.to_string(), "-o", "pid="]).output().map_err(|e| e.to_string())?;
        if status.status.code() == Some(1) && status.stdout.is_empty() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("Studio is still running. The installed version was left in place.".into())
}

// A slow launch is never killed. Only a failed spawn or an observed early crash warrants recovery.
fn relaunch(app: &Path) -> Result<(), String> {
    let mut child = Command::new(app.join("Contents/MacOS/FigCraftStudio"))
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    for _ in 0..60 {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => return Err(format!("Studio exited with {status}")),
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            _ => return Ok(()),
        }
    }
    Ok(())
}

fn finish(app: &Path, args: &[OsString]) -> Result<String, String> {
    let [pid, expected, mode, payload @ ..] = args else { return Err(USAGE.into()) };
    wait_for_exit(pid.to_str().ok_or(USAGE)?)?;
    if expected.to_str() != Some(&install::version(app)?) {
        return Err("Another process changed this installation.".into());
    }
    match (mode.to_str(), payload) {
        (Some("rollback"), []) => {
            install::rollback(app)?;
            relaunch(app)?;
            return Ok("Previous version restored.".into());
        }
        (Some("restart" | "on-quit"), [archive, hash, version]) => {
            install::apply(app, Path::new(archive), hash.to_str().ok_or(USAGE)?, version.to_str().ok_or(USAGE)?)?;
        }
        _ => return Err(USAGE.into()),
    }
    if mode == "restart"
        && let Err(reason) = relaunch(app)
    {
        install::rollback(app).map_err(|e| format!("{reason}. Recovery failed: {e}"))?;
        let _ = relaunch(app);
        return Err(format!("{reason}. Restored the previous version."));
    }
    Ok(format!("Installed Studio {}.", install::version(app)?))
}

fn after_exit(app: &Path, dir: &Path, args: &[OsString]) -> Result<(), String> {
    let result = finish(app, args);
    // Write atomically even if more than one window starts a helper.
    let message = match &result {
        Ok(message) => message.clone(),
        Err(e) => format!("Update failed: {e}"),
    };
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    use std::io::Write;
    file.write_all(message.as_bytes()).map_err(|e| e.to_string())?;
    file.persist(dir.join("last-result.txt")).map_err(|e| e.to_string())?;
    if let [_, _, _, archive, hash, version] = args
        && result.is_ok()
        && Path::new(archive).parent() == Some(dir)
        && Path::new(archive)
            .file_name()
            .is_some_and(|name| name.to_str() == Some(&format!("studio-{}-{}.zip", version.to_string_lossy(), hash.to_string_lossy())))
    {
        let _ = fs::remove_file(archive);
    }
    result.map(|_| ())
}

pub fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [cmd, target, rest @ ..] = args.as_slice() else { return Err(USAGE.into()) };
    let app = Path::new(target);
    match (cmd.to_str(), rest) {
        (Some("after-exit"), [dir, params @ ..]) => after_exit(app, Path::new(dir), params),
        (Some("rollback"), []) => install::rollback(app),
        (Some("install-local"), [archive, hash, version]) => {
            install::apply(app, Path::new(archive), hash.to_str().ok_or(USAGE)?, version.to_str().ok_or(USAGE)?)
        }
        (Some("check" | "upgrade"), []) => {
            let current = install::version(app)?;
            let Some(release) = feed::check(&current, false)? else {
                println!("Studio {current} is up to date.");
                return Ok(());
            };
            println!("Studio {current} → {}\n{}", release.version, release.notes);
            if cmd == "upgrade" {
                let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
                let archive = feed::download(&release, dir.path(), |_| {})?;
                install::apply(app, &archive, &release.sha256, &release.version)?;
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}
