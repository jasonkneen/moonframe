//! Setting properties of a clip or a track by name, as an agent or a form
//! does: the value goes through JSON, so every key the model has, and any
//! an app adds, is settable the same way.

use {
    super::{track_index, unlocked},
    crate::model::{Clip, Document, Extra, Track},
    serde_json::Value,
};

pub(super) fn clip(doc: &mut Document, id: &str, props: &Extra) -> Result<(), String> {
    if props.contains_key("id") {
        return Err("a clip's id cannot be set".to_owned());
    }
    let (t, c) = unlocked(doc, id)?;
    let mut clip: Clip = merge(&doc.tracks[t].clips[c], props)?;
    clip.start = doc.snap(clip.start.max(0.0));
    clip.duration = doc.snap(clip.duration);
    doc.tracks[t].clips[c] = clip;
    Ok(())
}

pub(super) fn track(doc: &mut Document, id: &str, props: &Extra) -> Result<(), String> {
    if props.contains_key("id") || props.contains_key("clips") {
        return Err("a track's id and clips are not set this way".to_owned());
    }
    let t = track_index(doc, id)?;
    // A locked track takes no change but being unlocked.
    if doc.tracks[t].locked && !props.keys().all(|k| k == "locked") {
        return Err(format!("{id} is locked"));
    }
    let track: Track = merge(&doc.tracks[t], props)?;
    if track.kind != doc.tracks[t].kind && !track.clips.is_empty() {
        return Err(format!("{id} has clips, so its kind stays"));
    }
    doc.tracks[t] = track;
    Ok(())
}

/// `value` with `props` written over it; a `null` removes a key.
fn merge<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &T,
    props: &Extra,
) -> Result<T, String> {
    let mut json = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let Value::Object(map) = &mut json else {
        return Err("not an object".to_owned());
    };
    for (key, value) in props {
        if value.is_null() {
            map.remove(key);
        } else {
            map.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(json).map_err(|e| format!("cannot set that: {e}"))
}
