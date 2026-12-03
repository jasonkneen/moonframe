//! Reading and writing an edit as a `.json` file. Only `.json` paths are
//! taken, so a message cannot have the provider overwrite another kind of
//! file, and a save goes to a file beside the target first, then takes its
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

pub(crate) fn write(path: &Path, doc: &Document) -> Result<(), String> {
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
