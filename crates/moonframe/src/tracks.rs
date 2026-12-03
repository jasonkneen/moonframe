//! `ui.tracks`: moonframe-edit's multitrack timeline, kept by mod and `id`
//! like any hosted view. The mod gives the edit document, the playhead and
//! the selection as props and hears each gesture as a message to its
//! `update`; the view never changes the document by itself. A mod applies
//! the operations an `edit` message carries (or hands them to a provider
//! that keeps the document) and passes the new document back.
//!
//! Props: `document` (the JSON of `plans/cutaway.md` as a table),
//! `playhead`, `selected` (clip ids), `peaks` (`{ [media] = { rate,
//! values } }`), `tool` (`select`, `blade`), `snap`, `follow`, `camera`
//! (`{ seq, fit = true }` or `{ seq, zoom = pixels per second }`),
//! `scroll_needs_focus`.
//!
//! Messages: `{ selected = ids }`, `{ seek = t }`, `{ edit = { ops, label
//! } }`, `{ play = true }`, `{ open = id }`, `{ tool = name }`, `{ zoom =
//! pixels per second }`.

use {
    crate::hosted::{HostView, Messenger, Registry, ViewInit},
    gpui_kit::{component::ActiveTheme as _, *},
    moonframe_core::Data,
    moonframe_edit::{
        Document,
        view::{Peaks, TimelineEvent, TimelineView, Tool},
    },
    std::{collections::HashMap, sync::Arc},
};

/// Registers the view as `tracks`, which `ui.tracks` names.
pub(crate) fn register(registry: &mut Registry) {
    registry.insert("tracks", TracksHost::new);
}

pub(crate) struct TracksHost {
    view: Entity<TimelineView>,
    /// The props as the mod last gave them, so an unchanged document or
    /// peaks are not read again.
    document: Data,
    peaks: Data,
    /// Why the document given is not one.
    problem: Option<String>,
    /// The last `camera` request acted on, by its `seq`.
    camera_seq: Option<Data>,
    _events: Subscription,
}

impl TracksHost {
    fn new(init: &ViewInit, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.new(TimelineView::new);
        let messenger: Messenger = init.messenger();
        let events = cx.subscribe(&view, move |_, _, event: &TimelineEvent, _| messenger.send(message(event)));
        let mut host = Self { view, document: Data::Nil, peaks: Data::Nil, problem: None, camera_seq: None, _events: events };
        host.set_props(init.props(), cx);
        host
    }
}

fn message(event: &TimelineEvent) -> Data {
    let one = |key: &str, value: Data| Data::map([(key.to_owned(), value)]);
    match event {
        TimelineEvent::Select(ids) => one("selected", Data::List(ids.iter().cloned().map(Data::String).collect())),
        TimelineEvent::Seek(t) => one("seek", Data::Number(*t)),
        TimelineEvent::Edit { ops, label } => {
            let ops = serde_json::to_value(ops).unwrap_or_default();
            let ops = moonframe_providers::from_json(&ops).unwrap_or_default();
            one("edit", Data::map([("ops".to_owned(), ops), ("label".to_owned(), Data::String(label.clone()))]))
        }
        TimelineEvent::Play => one("play", Data::Bool(true)),
        TimelineEvent::Open(id) => one("open", Data::String(id.clone())),
        TimelineEvent::Tool(tool) => one("tool", Data::String(tool.name().to_owned())),
        TimelineEvent::Zoom(pps) => one("zoom", Data::Number(f64::from(*pps))),
    }
}

/// The document a mod gave, read through JSON. Luau has one kind of
/// table, so an empty `media` comes as a list; it is a map here.
pub(crate) fn document(data: &Data) -> Result<Document, String> {
    let mut json = moonframe_providers::to_json(data);
    if let Some(media) = json.get_mut("media")
        && media.as_array().is_some_and(Vec::is_empty)
    {
        *media = serde_json::Value::Object(serde_json::Map::new());
    }
    for track in json.get_mut("tracks").and_then(|t| t.as_array_mut()).into_iter().flatten() {
        for clip in track.get_mut("clips").and_then(|c| c.as_array_mut()).into_iter().flatten() {
            if let Some(color) = clip.get_mut("color")
                && color.as_array().is_some_and(Vec::is_empty)
            {
                *color = serde_json::Value::Object(serde_json::Map::new());
            }
        }
    }
    Document::from_value(json)
}

fn peaks(data: &Data) -> HashMap<String, Peaks> {
    let Data::Map(map) = data else { return HashMap::new() };
    map.iter()
        .filter_map(|(media, entry)| {
            let rate = entry.get("rate").and_then(Data::as_f64)? as f32;
            let Some(Data::List(values)) = entry.get("values") else { return None };
            let values = values.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect();
            Some((media.clone(), Peaks { rate, values: Arc::new(values) }))
        })
        .collect()
}

fn strings(data: Option<&Data>) -> Vec<String> {
    match data {
        Some(Data::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Data::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn flag(props: &Data, key: &str, default: bool) -> bool {
    match props.get(key) {
        Some(Data::Bool(b)) => *b,
        _ => default,
    }
}

impl HostView for TracksHost {
    fn set_props(&mut self, given: &Data, cx: &mut Context<Self>) {
        let doc = given.get("document").cloned().unwrap_or_default();
        let read = (doc != self.document).then(|| {
            self.document = doc.clone();
            document(&doc)
        });
        let new_peaks = given.get("peaks").cloned().unwrap_or_default();
        let peaks = (new_peaks != self.peaks).then(|| {
            self.peaks = new_peaks.clone();
            peaks(&new_peaks)
        });
        let camera = given.get("camera").filter(|c| c.get("seq") != self.camera_seq.as_ref()).cloned();
        if let Some(camera) = &camera {
            self.camera_seq = camera.get("seq").cloned();
        }
        let playhead = given.get("playhead").and_then(Data::as_f64);
        let selected = strings(given.get("selected"));
        let tool = match given.get("tool") {
            Some(Data::String(name)) => Tool::from_name(name),
            _ => Tool::Select,
        };
        let (snap, follow, needs) = (flag(given, "snap", true), flag(given, "follow", true), flag(given, "scroll_needs_focus", false));
        let mut problem = self.problem.clone();
        self.view.update(cx, |view, cx| {
            match read {
                Some(Ok(doc)) => {
                    problem = None;
                    view.set_document(doc, cx);
                }
                Some(Err(why)) => problem = Some(why),
                None => {}
            }
            if let Some(peaks) = peaks {
                view.set_peaks(peaks, cx);
            }
            if let Some(t) = playhead {
                view.set_playhead(t, cx);
            }
            view.set_selected(selected, cx);
            view.set_tool(tool, cx);
            view.set_snap(snap);
            view.set_follow(follow);
            view.set_scroll_needs_focus(needs);
            if let Some(camera) = camera {
                if matches!(camera.get("fit"), Some(Data::Bool(true))) {
                    view.fit(cx);
                } else if let Some(pps) = camera.get("zoom").and_then(Data::as_f64) {
                    view.zoom_to(pps as f32, cx);
                }
            }
        });
        self.problem = problem;
        cx.notify();
    }
}

impl Render for TracksHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.clone().map(|problem| {
            let theme = cx.theme();
            div()
                .absolute()
                .bottom_2()
                .left_2()
                .right_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme.danger.opacity(0.15))
                .text_color(theme.danger)
                .text_xs()
                .child(problem)
        });
        div().relative().size_full().child(self.view.clone()).children(problem)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {
        super::{document, message},
        moonframe_core::Data,
        moonframe_edit::view::TimelineEvent,
    };

    #[test]
    fn a_luau_document_reads_with_empty_tables() {
        let clip = Data::map([
            ("id".to_owned(), Data::String("v1".into())),
            ("start".to_owned(), Data::Integer(0)),
            ("duration".to_owned(), Data::Number(2.5)),
            ("text".to_owned(), Data::String("Hi".into())),
            ("color".to_owned(), Data::List(Vec::new())),
        ]);
        let track = Data::map([
            ("id".to_owned(), Data::String("T1".into())),
            ("kind".to_owned(), Data::String("title".into())),
            ("clips".to_owned(), Data::List(vec![clip])),
        ]);
        let doc = Data::map([
            ("media".to_owned(), Data::List(Vec::new())),
            ("tracks".to_owned(), Data::List(vec![track])),
        ]);
        let doc = document(&doc).unwrap();
        assert_eq!(doc.tracks[0].clips[0].duration, 2.5);
        assert_eq!(doc.duration(), 2.5);
    }

    #[test]
    fn an_edit_reads_back_as_operations() {
        let event = TimelineEvent::Edit {
            ops: vec![moonframe_edit::Op::Split { clip: "v1".into(), at: 1.0 }],
            label: "Split".into(),
        };
        let data = message(&event);
        let ops = data.get("edit").and_then(|e| e.get("ops")).unwrap();
        let json = moonframe_providers::to_json(ops);
        assert_eq!(json[0]["op"], "split");
        assert_eq!(json[0]["clip"], "v1");
    }
}
