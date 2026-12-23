//! The bundle helper is also a one-time bridge for releases predating Studio updates.
#[cfg(target_os = "macos")]
mod helper;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    match helper::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Studio update failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Studio updates require macOS.");
    std::process::exit(1);
}
