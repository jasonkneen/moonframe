//! The GPUI timeline: draws a [`Document`] as rows of clips under a ruler,
//! with the playhead, markers, waveforms and the selection, and scrolls,
//! zooms and scrubs. It never changes its document: each edit gesture is
//! told to its owner as a [`TimelineEvent::Edit`] carrying the operations
//! it means, and the owner hands back the document it made of them with
//! [`TimelineView::set_document`].

// keep-sorted start
mod input;
pub mod layout;
mod paint;
mod palette;
// keep-sorted end

use {
    crate::{model::Document, ops::Op},
    gpui_kit::*,
    layout::{Camera, HEADER, Rows},
    std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc},
};
pub use {layout::timecode, palette::Palette};

/// What a press on a clip does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    // keep-sorted start
    /// Cuts the clip in two where it is pressed.
    Blade,
    /// Selects, moves and trims.
    #[default]
    Select,
    // keep-sorted end
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Blade => "blade",
            Self::Select => "select",
        }
    }

    pub fn from_name(name: &str) -> Self {
        if name == "blade" {
            Self::Blade
        } else {
            Self::Select
        }
    }
}

/// An edit or a request, for the view's owner to act on.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineEvent {
    // keep-sorted start
    /// Operations a gesture means, as one undoable step called `label`.
    Edit { ops: Vec<Op>, label: String },
    /// A clip double-clicked.
    Open(String),
    /// Space: start or stop playing.
    Play,
    /// The playhead moved to this time (a click on the ruler, a scrub, the
    /// arrow keys).
    Seek(f64),
    /// The chosen clips, by id.
    Select(Vec<String>),
    /// The tool changed (B and A keys).
    Tool(Tool),
    /// Pixels per second, after a zoom.
    Zoom(f32),
    // keep-sorted end
}

/// A media's loudness over time: `values` from 0 to 1, `rate` per second
/// of the media.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peaks {
    pub rate: f32,
    pub values: Arc<Vec<f32>>,
}

pub struct TimelineView {
    pub(crate) doc: Arc<Document>,
    pub(crate) rows: Rows,
    pub(crate) camera: Camera,
    /// The view's box in the window, as last drawn.
    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) playhead: f64,
    pub(crate) selected: Vec<String>,
    pub(crate) peaks: Arc<HashMap<String, Peaks>>,
    pub(crate) tool: Tool,
    /// Whether drags snap to edges, the playhead and markers.
    pub(crate) snap: bool,
    /// Whether the view scrolls to keep the playhead in sight as it moves.
    follow: bool,
    pub(crate) gesture: Option<input::Gesture>,
    pub(crate) hover: Option<input::Hit>,
    pub(crate) focus: FocusHandle,
    /// Fit the whole sequence once the view knows its width.
    fit_pending: bool,
    /// Scrolling only once the view has focus, inside a page that scrolls.
    pub(crate) scroll_needs_focus: bool,
}

impl EventEmitter<TimelineEvent> for TimelineView {}

impl Focusable for TimelineView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TimelineView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            doc: Arc::new(Document::default()),
            rows: Rows::default(),
            camera: Camera::default(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            playhead: 0.0,
            selected: Vec::new(),
            peaks: Arc::new(HashMap::new()),
            tool: Tool::Select,
            snap: true,
            follow: true,
            gesture: None,
            hover: None,
            focus: cx.focus_handle(),
            fit_pending: true,
            scroll_needs_focus: false,
        }
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn playhead(&self) -> f64 {
        self.playhead
    }

    pub fn selected(&self) -> &[String] {
        &self.selected
    }

    /// Shows `doc`. The selection keeps the clips still in it; the first
    /// document with clips is fitted to the width.
    pub fn set_document(&mut self, doc: Document, cx: &mut Context<Self>) {
        if *self.doc == doc {
            return;
        }
        let was_empty = self.doc.tracks.iter().all(|t| t.clips.is_empty());
        // A gesture's rows and clips belong to the old document.
        self.gesture = None;
        self.hover = None;
        self.rows = Rows::of(&doc);
        self.selected.retain(|id| doc.clip(id).is_some());
        self.doc = Arc::new(doc);
        if was_empty {
            self.fit_pending = true;
        }
        cx.notify();
    }

    pub fn set_playhead(&mut self, t: f64, cx: &mut Context<Self>) {
        let t = t.max(0.0);
        if (t - self.playhead).abs() < 1e-9 {
            return;
        }
        self.playhead = t;
        if self.follow && self.gesture.is_none() {
            let width = f32::from(self.bounds.get().size.width);
            if width > HEADER {
                self.camera.reveal(t, width);
            }
        }
        cx.notify();
    }

    pub fn set_selected(&mut self, selected: Vec<String>, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    pub fn set_peaks(&mut self, peaks: HashMap<String, Peaks>, cx: &mut Context<Self>) {
        if *self.peaks != peaks {
            self.peaks = Arc::new(peaks);
            cx.notify();
        }
    }

    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.tool != tool {
            self.tool = tool;
            cx.notify();
        }
    }

    pub fn set_snap(&mut self, snap: bool) {
        self.snap = snap;
    }

    pub fn set_follow(&mut self, follow: bool) {
        self.follow = follow;
    }

    pub fn set_scroll_needs_focus(&mut self, needs: bool) {
        self.scroll_needs_focus = needs;
    }

    /// Shows the whole sequence across the width.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let width = f32::from(self.bounds.get().size.width);
        if width <= HEADER {
            self.fit_pending = true;
            return;
        }
        self.camera.fit(self.doc.duration(), width);
        cx.emit(TimelineEvent::Zoom(self.camera.pps));
        cx.notify();
    }

    /// Zooms by `factor` around the playhead (or the left edge when the
    /// playhead is out of sight).
    pub fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let width = f32::from(self.bounds.get().size.width);
        let x = self.camera.x(self.playhead);
        let x = if x >= HEADER && x <= width {
            x
        } else {
            HEADER
        };
        self.camera.zoom_at(self.camera.pps * factor, x);
        cx.emit(TimelineEvent::Zoom(self.camera.pps));
        cx.notify();
    }

    /// Sets the zoom to `pps` pixels per second around the playhead.
    pub fn zoom_to(&mut self, pps: f32, cx: &mut Context<Self>) {
        if (pps - self.camera.pps).abs() > 1e-3 {
            self.zoom_by(pps / self.camera.pps, cx);
        }
    }

    pub(crate) fn select(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if self.selected != ids {
            self.selected = ids.clone();
            cx.emit(TimelineEvent::Select(ids));
            cx.notify();
        }
    }

    pub(crate) fn edit(&mut self, ops: Vec<Op>, label: String, cx: &mut Context<Self>) {
        if !ops.is_empty() {
            cx.emit(TimelineEvent::Edit { ops, label });
        }
    }
}

impl Render for TimelineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(self.bounds.get().size.width);
        if self.fit_pending && width > HEADER && self.doc.duration() > 0.0 {
            self.fit_pending = false;
            self.camera.fit(self.doc.duration(), width);
        }
        let palette = Palette::of(cx);
        let shown = paint::Shown::of(self);
        let view = cx.entity();
        let bounds = self.bounds.clone();
        let canvas = canvas(
            move |b, _, _| bounds.set(b),
            move |b, (), window, cx| {
                paint::paint(&shown, b, palette, window, cx);
                input::listen_while_dragging(&view, window);
            },
        )
        .size_full();
        let _ = window;
        div()
            .id("timeline")
            .key_context("Timeline")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(palette.background)
            .cursor(input::cursor(self))
            .on_mouse_down(MouseButton::Left, cx.listener(input::down))
            .on_mouse_move(cx.listener(input::hover))
            .on_scroll(cx.listener(input::scroll))
            .on_pinch(cx.listener(input::pinch))
            .on_key_down(cx.listener(input::key))
            .child(canvas)
    }
}
