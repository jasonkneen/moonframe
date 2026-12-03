//! Where each file was left, so it opens there again: a small JSON file in
//! the user's state folder. Jellyfin keeps its own (the library passes a
//! `start`); this is for files and shares.

use {
    serde_json::{Map, Value, json},
    std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    },
};

/// Nearer the start than this is not worth resuming.
const AT_LEAST: f64 = 30.;
/// Nearer the end than this (or a tenth of a short film) counts as watched.
const NEAR_END: f64 = 90.;
/// The most files remembered; the oldest go first.
const KEEP: usize = 500;

pub struct Places {
    path: PathBuf,
    places: Map<String, Value>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl Places {
    pub fn load() -> Self {
        let folder = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
            })
            .unwrap_or_else(std::env::temp_dir)
            .join("moonframe/matinee");
        Self::at(folder.join("places.json"))
    }

    fn at(path: PathBuf) -> Self {
        let places = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok())
            .unwrap_or_default();
        Self { path, places }
    }

    /// Where to open `file`: where it was left, if that is worth it.
    pub fn start(&self, file: &str) -> Option<f64> {
        self.places
            .get(file)
            .and_then(|place| place["position"].as_f64())
    }

    /// Remembers `position` in `file`, or forgets it near either end.
    pub fn keep(&mut self, file: &str, position: f64, duration: f64) {
        // A short film's credits are shorter too.
        let near_end = NEAR_END.min(duration * 0.1);
        if position < AT_LEAST || (duration > 0. && position > duration - near_end) {
            if self.places.remove(file).is_none() {
                return;
            }
        } else {
            self.places.insert(
                file.to_owned(),
                json!({ "position": position, "duration": duration, "at": now() }),
            );
            if self.places.len() > KEEP {
                let oldest = self
                    .places
                    .iter()
                    .min_by_key(|(_, place)| place["at"].as_u64().unwrap_or(0))
                    .map(|(name, _)| name.clone());
                if let Some(oldest) = oldest {
                    self.places.remove(&oldest);
                }
            }
        }
        self.save();
    }

    /// Saves the places, this user's alone (what they watched): the
    /// folder 0700, the file 0600.
    fn save(&self) {
        use std::{
            io::Write,
            os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        };
        if let Some(folder) = self.path.parent() {
            let _ = fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder);
            let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
        }
        let text = Value::Object(self.places.clone()).to_string();
        // Written beside, then moved: a crash never leaves half a file.
        let partial = self.path.with_extension("json.partial");
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&partial)
            .and_then(|mut file| file.write_all(text.as_bytes()));
        if written.is_ok() {
            let _ = fs::rename(&partial, &self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_kept_between_the_ends_only() {
        let folder = std::env::temp_dir().join(format!("matinee-places-{}", std::process::id()));
        let path = folder.join("places.json");
        let mut places = Places::at(path.clone());
        places.keep("/a.mkv", 600., 3600.);
        places.keep("/b.mkv", 10., 3600.);
        assert_eq!(Places::at(path.clone()).start("/a.mkv"), Some(600.));
        assert_eq!(Places::at(path.clone()).start("/b.mkv"), None);
        places.keep("/a.mkv", 3590., 3600.);
        assert_eq!(Places::at(path.clone()).start("/a.mkv"), None);
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(folder);
    }
}
