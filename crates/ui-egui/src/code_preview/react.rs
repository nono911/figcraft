//! Only an explicit native folder choice or a just-created import authorizes a
//! project. A document can nominate a source id, never a script or a local path.
use super::{FigApp, Path, PathBuf, json, register, tr, verified, worker};
use std::process::Command;

fn sibling(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let stem = path.file_stem().ok_or("Choose a local project archive.")?;
    for n in 1..=1000 {
        let mut name = stem.to_owned();
        name.push(suffix);
        if n > 1 {
            name.push(format!("-{n}"));
        }
        let dir = path.with_file_name(name);
        if !dir.try_exists().unwrap_or(true) && !dir.is_symlink() {
            return Ok(dir);
        }
    }
    Err(tr("Choose another destination for the project.").to_owned())
}

pub(super) fn convert(app: &mut FigApp, path: &Path) -> Result<serde_json::Value, String> {
    use figcraft_engine::file_access::{Access, allow};
    let dest = super::workspace::base(app)?.join(path.file_name().ok_or("Missing archive name")?);
    let source = sibling(&dest, "-source")?;
    let project = sibling(&dest, "-react")?;
    // The same import runs from the local picker and the launch-scoped test harness.
    allow(path, Access::Read).map_err(|e| e.to_string())?;
    allow(&source, Access::Write).map_err(|e| e.to_string())?;
    allow(&project, Access::Write).map_err(|e| e.to_string())?;
    let script = worker::helper()?.with_file_name("react_project").join("convert.py");
    if !script.is_file() {
        return Err(tr("The React converter is missing from this installation.").to_owned());
    }
    let mut result = app
        .try_run_user("file.importCodePreview", json!({"path":path,"directory":source}))
        .map_err(|error| format!("{} {error}", tr("The ZIP could not be imported.")))?;
    register(app, &result);
    let layout = json!({"frames":result["frames"],"pages":result["pages"],"artboards":result["artboards"]});
    figcraft_engine::file_access::write(source.join(".figcraft-import.json"), &serde_json::to_vec(&layout).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    // The converter only parses the approved files. Never run project code,
    // npm scripts or a project-selected interpreter during import.
    let run = Command::new(worker::python())
        .args(["-I", "-B"])
        .arg(script)
        .arg(&source)
        .arg(&project)
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin")
        .output()
        .map_err(|err| err.to_string())?;
    let source_id = result["sourceId"].as_str().unwrap_or_default();
    if !run.status.success() || !verified(&project, source_id) {
        let error = String::from_utf8_lossy(&run.stderr);
        return Err(format!("{} {}", tr("Only the HTML copy was imported."), error.lines().last().unwrap_or_default()));
    }
    result["directory"] = json!(project);
    register(app, &result);
    let entry = project.join("Project.figcraft");
    if entry.try_exists().unwrap_or(true) || entry.is_symlink() {
        return Err(tr("Save the new document manually. Project.figcraft already exists.").to_owned());
    }
    if app.run_user("file.save", json!({"path":entry})).is_none() {
        return Err(tr("The source was converted, but the project document could not be saved.").to_owned());
    }
    app.toast(format!("{} {}. {}", tr("Created design in"), project.display(), tr("Double-click any frame to edit its layers on the canvas.")));
    Ok(result)
}

pub(crate) fn convert_dialog(app: &mut FigApp) {
    app.pick_file(tr("Import ZIP as editable design"), &["zip"], false, |app, picked| {
        if let Some(path) = picked["path"].as_str()
            && let Err(why) = convert(app, Path::new(path))
        {
            app.show_error(why);
        }
    });
}

pub(crate) fn open_dialog(app: &mut FigApp) {
    app.pick_folder(tr("Choose a linked design folder"), open_project);
}

pub(super) fn open_project(app: &mut FigApp, root: PathBuf) {
    let entry = root.join("Project.figcraft");
    let marker = root.join(".figcraft-react.json");
    let source = figcraft_engine::file_access::read_capped(root.join(".figcraft-code-preview-id"), 64)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default();
    if !verified(&root, &source) || entry.is_symlink() || !entry.is_file() || marker.is_symlink() || !marker.is_file() {
        app.show_error(tr("Choose a converted React project with Project.figcraft, its manifest and the src folder.").to_owned());
        return;
    }
    let root = match super::workspace::design(app, &root, &source) {
        Ok(copy) => copy,
        Err(e) => {
            app.show_error(e);
            return;
        }
    };
    let entry = root.join("Project.figcraft");
    if entry.is_symlink() || !entry.is_file() {
        app.show_error(tr("Missing design document.").to_owned());
        return;
    }
    if app.run_user("file.open", json!({"path":entry})).is_some() {
        register(app, &json!({"sourceId":source,"directory":root}));
        app.toast(tr("Editing a design copy. Your original files stay unchanged."));
    }
}
