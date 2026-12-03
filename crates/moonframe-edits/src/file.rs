//! Reading and writing an edit as a `.json` file. Only `.json` paths are
//! taken, and only a new file or an edit already there is written, never
//! through a link, so a message cannot have the provider overwrite another
//! file; a save goes to a file beside the target first, then takes its
//! place, so a crash never leaves half an edit.

use {
    moonframe_edit::Document,
    std::path::{Path, PathBuf},
};

/// `~/` made the home folder.
pub(crate) fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// `path` if it is absolute and ends in `.json`.
pub(crate) fn checked(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not a full path", path.display()));
    }
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return Err(format!("{} is not a .json file", path.display()));
    }
    Ok(path.to_path_buf())
}

pub(crate) fn read(path: &Path) -> Result<Document, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Document::from_json(&text)
}

/// Whether the file holds an edit: a JSON object with a list of tracks.
/// Every other key of a document has a default, so reading as one is not
/// enough to tell.
fn is_edit(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|value| value.get("tracks").is_some_and(serde_json::Value::is_array))
}

/// Whether `path` may be written: a new file, or an edit already there.
/// A link is never followed, and another kind of `.json` (a settings file,
/// a package manifest) is never replaced by an edit.
fn writable(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot look at {}: {e}", path.display())),
        Ok(meta) if !meta.is_file() => Err(format!("{} is not a plain file", path.display())),
        Ok(_) if !is_edit(path) => Err(format!(
            "{} is not an edit, so it is left as it is",
            path.display()
        )),
        Ok(_) => Ok(()),
    }
}

pub(crate) fn write(path: &Path, doc: &Document) -> Result<(), String> {
    writable(path)?;
    let text = doc.to_json_pretty() + "\n";
    let mut temp = path.as_os_str().to_owned();
    temp.push(".saving");
    let temp = PathBuf::from(temp);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
    }
    std::fs::write(&temp, text)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|e| format!("cannot save {}: {e}", path.display()))
}
