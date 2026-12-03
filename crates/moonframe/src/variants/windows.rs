//! Live variants (`moonframe variants show`): each variant the real app in
//! a window of its own, every one placed in a cell of a grid over the
//! screen and zoomed out to show its whole size, so they are all there at
//! once, clickable, and reload as their files change.
//!
//! In such a window ⌘= and ⌘− zoom it, ⇧⌘= and ⇧⌘− zoom every window of
//! the folder together (through a file they all follow), ⌘0 fits it to its
//! cell again, and ⇧⌘↩ switches it between the whole screen at 100% and
//! its cell. `moonframe variants close` closes them.

use {
    super::{
        child, grid,
        runs::{self, Base},
        spec::{Spec, Variant},
    },
    crate::paths,
    gpui_kit::{App, Bounds, KeyBinding, Pixels, point, px, size},
    std::{
        path::{Path, PathBuf},
        process::Command,
        time::Duration,
    },
};

/// How much one ⌘= or ⌘− zooms.
pub(crate) const STEP: f32 = 1.15;
/// How often a window looks at the shared zoom.
const FOLLOW: Duration = Duration::from_millis(300);

/// What a zoom key in a live variant window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    In,
    Out,
    AllIn,
    AllOut,
    Fit,
    Full,
}

/// A zoom key in a live variant window.
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = moonframe, no_json)]
pub(crate) struct VariantZoom {
    pub(crate) step: Step,
}

/// Whether this run is a live window of `variants show`.
pub(crate) fn live() -> bool {
    child::cell_asked().is_some()
}

/// The zoom keys and the shared zoom, in a live variant window.
pub(crate) fn start(cx: &mut App) {
    if !live() {
        return;
    }
    let context = Some("MoonframeApp && variant");
    let key = |keys: &'static str, step| KeyBinding::new(keys, VariantZoom { step }, context);
    cx.bind_keys([
        key("cmd-=", Step::In),
        key("cmd--", Step::Out),
        key("cmd-shift-=", Step::AllIn),
        key("cmd-+", Step::AllIn),
        key("cmd-shift--", Step::AllOut),
        key("cmd-_", Step::AllOut),
        key("cmd-0", Step::Fit),
        key("cmd-shift-enter", Step::Full),
    ]);
    let Some(file) = child::sync_file().map(Path::to_owned) else {
        return;
    };
    cx.spawn(async move |cx| {
        let mut seen = shared_zoom(&file);
        loop {
            cx.background_executor().timer(FOLLOW).await;
            let now = shared_zoom(&file);
            if now != seen {
                seen = now;
                if let Some(scale) = now {
                    cx.update(|cx| crate::app::zoom_every(scale, cx));
                }
            }
        }
    })
    .detach();
}

/// The zoom the folder's windows share, if one was set.
fn shared_zoom(file: &Path) -> Option<f32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.trim()
        .parse()
        .ok()
        .filter(|scale: &f32| scale.is_finite())
}

/// Sets the zoom every live window of this folder follows.
pub(crate) fn share_zoom(scale: f32) {
    if let Some(file) = child::sync_file()
        && let Err(problem) = std::fs::write(file, format!("{scale}\n"))
    {
        tracing::warn!("cannot share the zoom: {problem}");
    }
}

/// The new zoom for `step` from `now`; `Full` is the window's own.
pub(crate) fn next_zoom(step: Step, now: f32) -> f32 {
    match step {
        Step::In | Step::AllIn => now * STEP,
        Step::Out | Step::AllOut => now / STEP,
        Step::Fit => grid::fit(),
        Step::Full => 1.,
    }
}

/// The window's place in its grid cell on `screen` (the part of it windows
/// may use), and its zoom set to fit: `None` unless this is a live window.
pub(crate) fn place(screen: Option<Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
    let (index, count) = child::cell_asked()?;
    let screen = screen?;
    let area = (
        f32::from(screen.origin.x),
        f32::from(screen.origin.y),
        f32::from(screen.size.width),
        f32::from(screen.size.height),
    );
    let variant = child::size_asked().unwrap_or((1280., 800.));
    let cell = grid::cell(area, index, count, variant);
    grid::set_fit(cell.zoom);
    crate::zoom::set_scale(cell.zoom);
    Some(Bounds {
        origin: point(px(cell.x), px(cell.y)),
        size: size(px(cell.width), px(cell.height)),
    })
}

/// Where this folder's live windows keep what they share.
fn folder(spec: &Spec) -> PathBuf {
    paths::cache()
        .join("variants")
        .join(super::folder_key(&spec.dir))
}

/// The record of open live windows: one `<pid> <folder key>` per line.
fn record() -> PathBuf {
    paths::cache().join("variants").join("windows")
}

/// `variants show DIR`: the variants `wanted` live, each in its cell,
/// after closing this folder's windows from before.
pub(super) fn show(base: &Base, spec: &Spec, wanted: &[&Variant]) -> Result<(), String> {
    let key = super::folder_key(&spec.dir);
    close(Some(&key));
    let folder = folder(spec);
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let sync = folder.join("zoom");
    let _ = std::fs::remove_file(&sync);
    let mut opened = Vec::new();
    for (index, variant) in wanted.iter().enumerate() {
        let state = folder.join("live").join(variant.key());
        let extra = [
            child::CELL.to_owned(),
            format!("{index}/{}", wanted.len()),
            child::SYNC.to_owned(),
            sync.display().to_string(),
            "--background".to_owned(),
        ];
        let pid = runs::launch(base, spec, variant, &state, &extra)?;
        println!("{} {}: live (process {pid})", variant.letter, variant.name);
        opened.push(format!("{pid} {key}"));
    }
    let mut lines = read_record();
    lines.extend(opened);
    write_record(&lines);
    println!(
        "show: {} live windows. In one: ⌘= ⌘− zoom it, ⇧⌘= ⇧⌘− zoom all, ⌘0 fits it, ⇧⌘↩ whole screen at 100%; \
         edits to a variant's files show at once; `moonframe variants close` closes them",
        wanted.len()
    );
    Ok(())
}

fn read_record() -> Vec<String> {
    std::fs::read_to_string(record())
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn write_record(lines: &[String]) {
    let file = record();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    if let Err(problem) = std::fs::write(&file, text) {
        eprintln!("{}: {problem}", file.display());
    }
}

/// Whether process `pid` is still a live variant window: a process id can
/// be reused, so its command line must say so too.
fn is_live_window(pid: u32) -> bool {
    Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(child::CELL))
}

/// Closes the live windows recorded for the folder `key`, or every one;
/// says how many it closed.
pub(super) fn close(key: Option<&str>) -> usize {
    let mut kept = Vec::new();
    let mut closed = 0;
    for line in read_record() {
        let (pid, folder) = line.split_once(' ').unwrap_or((&line, ""));
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if key.is_some_and(|key| key != folder) {
            kept.push(line.clone());
            continue;
        }
        if is_live_window(pid) {
            let stopped = Command::new("kill")
                .arg(pid.to_string())
                .status()
                .is_ok_and(|status| status.success());
            closed += usize::from(stopped);
        }
    }
    write_record(&kept);
    closed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_zoom_in_out_and_back() {
        assert!((next_zoom(Step::In, 0.5) - 0.575).abs() < 1e-4);
        assert!((next_zoom(Step::AllOut, 0.575) - 0.5).abs() < 1e-4);
        assert_eq!(next_zoom(Step::Full, 0.4), 1.);
        assert_eq!(next_zoom(Step::Fit, 0.9), grid::fit());
    }

    #[test]
    fn the_shared_zoom_reads_back() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let file = dir.path().join("zoom");
        assert_eq!(shared_zoom(&file), None);
        std::fs::write(&file, "0.6\n").map_err(|error| error.to_string())?;
        assert_eq!(shared_zoom(&file), Some(0.6));
        std::fs::write(&file, "NaN").map_err(|error| error.to_string())?;
        assert_eq!(shared_zoom(&file), None);
        Ok(())
    }
}
