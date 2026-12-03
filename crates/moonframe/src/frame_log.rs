//! GPUI's frame statistics for benchmarks (`just tabbench`), with the
//! `profiler` feature.
//!
//! `MOONFRAME_FRAME_LOG=/absolute/file.jsonl` appends the main window's
//! statistics once a second, each line the totals since launch: a reader
//! subtracts two lines to get what happened between them. Histograms are
//! `[[nanoseconds, count], ...]`, one pair per recorded bucket.
//! `MOONFRAME_FRAME_OVERLAY=minimal|full` paints GPUI's own frame-time panel
//! over the window, to watch while switching by hand.
//!
//! While logging, the window is not held to GPUI's 30 frames a second for
//! windows without focus, so a run in the background (`--background`, which
//! leaves the user's focus alone) draws at the display's rate as a focused
//! window would.

use {
    gpui_kit::{App, DebugFrameOverlayMode, Window, WindowOptions},
    hdrhistogram::Histogram,
    serde_json::{Value, json},
    std::{
        fs::OpenOptions,
        io::Write as _,
        path::PathBuf,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, SystemTime, UNIX_EPOCH},
    },
};

static SCHEDULED: AtomicBool = AtomicBool::new(false);

/// How often a line is appended.
const EVERY: Duration = Duration::from_secs(1);

fn log_path() -> Option<PathBuf> {
    std::env::var_os("MOONFRAME_FRAME_LOG")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// `options` for the main window: while logging, frames are not slowed for
/// a window without focus.
pub(crate) fn window_options(options: WindowOptions) -> WindowOptions {
    if log_path().is_none() {
        return options;
    }
    WindowOptions {
        inactive_frame_interval: None,
        ..options
    }
}

/// Starts the log and the overlay the environment asks for, once.
pub(crate) fn schedule(window: &mut Window, cx: &App) {
    if SCHEDULED.swap(true, Ordering::Relaxed) {
        return;
    }
    let overlay = match std::env::var("MOONFRAME_FRAME_OVERLAY").as_deref() {
        Ok("full") => DebugFrameOverlayMode::Full,
        Ok("minimal" | "1") => DebugFrameOverlayMode::Minimal,
        _ => DebugFrameOverlayMode::Hidden,
    };
    if overlay != DebugFrameOverlayMode::Hidden {
        window.set_debug_frame_overlay_mode(overlay);
    }
    let Some(path) = log_path() else {
        return;
    };
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                let Ok(line) = cx.update(|window, _| snapshot(window)) else {
                    return;
                };
                let appended = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut file| writeln!(file, "{line}"));
                if let Err(error) = appended {
                    tracing::warn!("frame log {}: {error}", path.display());
                    return;
                }
            }
        })
        .detach();
}

/// The window's statistics so far, as one JSON line.
fn snapshot(window: &Window) -> Value {
    let frames = window.frame_duration_snapshot();
    let input = window.input_latency_snapshot();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let by_refresh: Vec<Value> = frames
        .by_refresh_interval
        .iter()
        .map(|frames| {
            json!({
                "refresh_ns": frames.refresh_interval.map(|interval| interval.as_nanos()),
                "drawn": frames.frames_drawn,
                "on_time": frames.frames_on_time,
                "late": frames.frames_late,
                "missed_refreshes": frames.missed_refreshes,
                "unmeasured": frames.frames_unmeasured,
                "work": recorded(&frames.work),
                "draw": recorded(&frames.draw_duration),
                "input_work": recorded(&frames.input_work),
            })
        })
        .collect();
    json!({
        "unix_ms": millis,
        "dirty_to_present": recorded(&frames.dirty_to_present_histogram),
        "draw": recorded(&frames.draw_duration_histogram),
        "present_interval": recorded(&frames.present_interval_histogram),
        "input_latency": recorded(&input.latency_histogram),
        "by_refresh": by_refresh,
    })
}

/// Each recorded bucket of `histogram` as `[nanoseconds, count]`.
fn recorded(histogram: &Histogram<u64>) -> Value {
    histogram
        .iter_recorded()
        .map(|bucket| json!([bucket.value_iterated_to(), bucket.count_at_value()]))
        .collect()
}
