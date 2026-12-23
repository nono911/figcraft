//! Offline operator recovery. This takes the local run folder, the original panel profile and
//! one missing stage. It never receives a user message or connects to the active document.
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let root = args.next().ok_or("Missing run directory")?;
    let profile = args.next().ok_or("Missing profile")?;
    let key = args.next().ok_or("Missing stage")?;
    figcraft_agent::session::resume_studio_artifact(std::path::Path::new(&root), std::path::Path::new(&profile), &key)
}
