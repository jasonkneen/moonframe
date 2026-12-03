//! `moonframe variants apply DIR LETTER`: the picked variant made real, its
//! files copied over the app's. Each file goes where the app reads it from
//! now (the highest app folder that has it); a new file goes beside the
//! others, or `--into` says where. A `style.luau` is not copied: in the
//! variant it merged over the app's, so its rules are merged in by hand.

use {
    super::spec::Variant,
    moonframe_core::Roots,
    std::path::{Path, PathBuf},
};

/// Every file under `dir`, relative to it, skipping hidden ones.
fn files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        let listing =
            std::fs::read_dir(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        for item in listing.flatten() {
            if item.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = item.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(relative) = path.strip_prefix(dir) {
                found.push(relative.to_owned());
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Where each of `files` goes: `(relative, destination)`.
fn destinations(
    roots: &Roots,
    files: &[PathBuf],
    into: Option<&Path>,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if let Some(into) = into {
        return Ok(files
            .iter()
            .map(|file| (file.clone(), into.join(file)))
            .collect());
    }
    let found: Vec<(PathBuf, Option<PathBuf>)> = files
        .iter()
        .map(|file| (file.clone(), roots.file(&file.to_string_lossy())))
        .collect();
    // The folder of the files it replaces, for the ones it adds.
    let home = found.iter().find_map(|(file, now)| {
        let now = now.as_ref()?;
        let mut folder = now.as_path();
        for _ in file.components() {
            folder = folder.parent()?;
        }
        Some(folder.to_owned())
    });
    found
        .into_iter()
        .map(|(file, now)| match (now, &home) {
            (Some(now), _) => Ok((file, now)),
            (None, Some(home)) => Ok((file.clone(), home.join(&file))),
            (None, None) => Err(format!(
                "{} is new and replaces nothing to say where it goes: pass --into FOLDER",
                file.display()
            )),
        })
        .collect()
}

/// Whether `file` is merged over the app's rather than replacing it.
fn merges(file: &Path) -> bool {
    file == Path::new("style.luau")
}

/// Copies `variant`'s files over the app's in `roots`; with `dry`, only
/// says what it would do.
pub(super) fn apply(
    roots: &Roots,
    variant: &Variant,
    into: Option<&Path>,
    dry: bool,
) -> Result<(), String> {
    if variant.app.is_some() || variant.binary.is_some() {
        return Err(format!(
            "variant {} runs another checkout: merge that branch instead",
            variant.letter
        ));
    }
    let Some(overlay) = variant.overlay() else {
        println!(
            "variant {} changes nothing: the app stays as it is",
            variant.letter
        );
        return Ok(());
    };
    let files = files(overlay)?;
    if files.is_empty() {
        println!(
            "variant {} changes nothing: the app stays as it is",
            variant.letter
        );
        return Ok(());
    }
    for (file, destination) in destinations(roots, &files, into)? {
        if merges(&file) && destination.is_file() {
            println!(
                "{} merges over {}: copy its rules into that file by hand",
                overlay.join(&file).display(),
                destination.display()
            );
            continue;
        }
        println!("{} -> {}", file.display(), destination.display());
        if dry {
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        std::fs::copy(overlay.join(&file), &destination)
            .map_err(|error| format!("{}: {error}", destination.display()))?;
    }
    if !dry {
        println!(
            "applied variant {} ({}); check it with `moonframe --check`",
            variant.letter, variant.name
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_where_the_app_reads_them_from() -> Result<(), String> {
        let app = tempfile::tempdir().map_err(|error| error.to_string())?;
        let status = app.path().join("mods/status");
        std::fs::create_dir_all(&status).map_err(|error| error.to_string())?;
        std::fs::write(status.join("main.luau"), "").map_err(|error| error.to_string())?;
        let roots = Roots::from(app.path());
        let files = [
            PathBuf::from("mods/status/main.luau"),
            PathBuf::from("components/pill.luau"),
        ];
        let placed = destinations(&roots, &files, None)?;
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        assert_eq!(real(&placed[0].1), real(&status.join("main.luau")));
        assert_eq!(
            real(
                placed[1]
                    .1
                    .parent()
                    .and_then(Path::parent)
                    .unwrap_or(Path::new("/"))
            ),
            real(app.path())
        );
        assert!(
            destinations(&roots, &files[1..], None).is_err(),
            "nothing to place it beside"
        );
        let into = destinations(&roots, &files[1..], Some(Path::new("/x")))?;
        assert_eq!(into[0].1, PathBuf::from("/x/components/pill.luau"));
        Ok(())
    }
}
