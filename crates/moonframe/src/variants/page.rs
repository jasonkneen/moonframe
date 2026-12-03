//! The overview page: every variant's picture in a grid of tiles, as a
//! browser shows all its tabs, for Sheprd (or any browser). A click zooms
//! a tile; **Pick**, **Try live** and **More like these** send the choice
//! to the agent in Sheprd, or copy it elsewhere. While `variants watch`
//! runs, tiles redraw as their pictures change.

use {
    super::spec::Spec,
    std::path::{Path, PathBuf},
};

/// What the page shows of one variant.
pub(super) struct Tile {
    pub(super) letter: char,
    pub(super) key: String,
    pub(super) name: String,
    pub(super) note: Option<String>,
    /// The pictures' file names beside the page, if drawn.
    pub(super) light: Option<String>,
    pub(super) dark: Option<String>,
}

const STYLE: &str = r#"
:root { color-scheme: light dark; --gap: 22px; }
body { margin: 0; font: 13px/1.4 -apple-system, system-ui, sans-serif; }
.vf-top { position: sticky; top: 0; z-index: 2; display: flex; gap: 10px; align-items: center;
  padding: 12px 24px; backdrop-filter: blur(12px); background: color-mix(in srgb, Canvas 80%, transparent);
  border-bottom: 1px solid #8883; }
.vf-top h1 { font-size: 15px; margin: 0; flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.vf-top .vf-count { opacity: .6; font-weight: 400; margin-left: 6px; }
.vf-top input { width: 200px; padding: 5px 10px; border-radius: 7px; border: 1px solid #8885; background: Canvas; color: CanvasText; }
.vf-seg { display: flex; border: 1px solid #8885; border-radius: 7px; overflow: hidden; }
.vf-seg button { border: 0; padding: 5px 10px; background: transparent; color: inherit; font: inherit; cursor: pointer; }
.vf-seg button[aria-pressed="true"] { background: #8883; font-weight: 600; }
.vf-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(var(--tile, 340px), 1fr));
  gap: var(--gap); padding: 24px; }
.vf-tile { border-radius: 10px; overflow: hidden; background: Canvas; align-self: start;
  box-shadow: 0 1px 3px #0002, 0 0 0 1px #8883; cursor: zoom-in; transition: transform .12s, box-shadow .12s; }
.vf-tile:hover { transform: translateY(-2px); box-shadow: 0 6px 20px #0003, 0 0 0 1px #8885; }
.vf-tile[hidden] { display: none; }
.vf-head { display: flex; gap: 8px; align-items: center; padding: 6px 10px; background: Canvas; }
.vf-head .vf-x { border: 0; background: none; color: inherit; opacity: .5; cursor: pointer; font-size: 14px; padding: 0 2px; }
.vf-head .vf-x:hover { opacity: 1; }
.vf-letter { font-weight: 600; font-size: 11px; padding: 1px 6px; border-radius: 5px;
  background: color-mix(in srgb, AccentColor 18%, transparent); color: AccentColor; }
.vf-name { flex: 1; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.vf-pick { border: 1px solid #8885; border-radius: 6px; background: Canvas; color: inherit; font: inherit;
  font-size: 11px; padding: 1px 8px; cursor: pointer; opacity: 0; transition: opacity .12s; }
.vf-tile:hover .vf-pick { opacity: 1; }
.vf-shot { aspect-ratio: var(--ratio); display: block; width: 100%; object-fit: cover; object-position: top left; }
.vf-missing { aspect-ratio: var(--ratio); display: grid; place-items: center; opacity: .55; padding: 12px; text-align: center; }
.vf-note { padding: 6px 10px 8px; opacity: .7; font-size: 12px; background: Canvas; }
.vf-more { display: grid; place-items: center; min-height: 160px; aspect-ratio: var(--ratio); font-size: 56px; font-weight: 200; opacity: .55;
  border-radius: 10px; background: color-mix(in srgb, CanvasText 10%, Canvas); cursor: pointer; border: 0; color: inherit; }
.vf-more:hover { opacity: .85; }
.vf-zoom { position: fixed; inset: 0; z-index: 5; display: flex; flex-direction: column; gap: 12px; padding: 20px 28px;
  background: color-mix(in srgb, Canvas 92%, transparent); backdrop-filter: blur(8px); }
.vf-zoom[hidden] { display: none; }
.vf-zoom .vf-bar { display: flex; gap: 8px; align-items: center; }
.vf-zoom .vf-bar strong { flex: 1; font-size: 15px; }
.vf-zoom button { border: 1px solid #8885; border-radius: 7px; background: Canvas; color: inherit; font: inherit; padding: 5px 12px; cursor: pointer; }
.vf-zoom .vf-big { flex: 1; min-height: 0; display: grid; place-items: center; }
.vf-zoom .vf-big img { max-width: 100%; max-height: 100%; border-radius: 10px; box-shadow: 0 10px 40px #0004; }
.vf-zoom p { margin: 0; opacity: .75; }
"#;

const SCRIPT: &str = r#"
const state = { look: "auto", hidden: new Set(), at: -1, stamp: VARIANTS.stamp };
const dark = () => state.look === "dark" || (state.look === "auto" && matchMedia("(prefers-color-scheme: dark)").matches);
const src = (v) => { const file = dark() ? (v.dark || v.light) : (v.light || v.dark); return file ? `${file}?${state.stamp}` : null; };
const grid = document.getElementById("grid");
document.documentElement.style.setProperty("--ratio", `${VARIANTS.size[0]} / ${VARIANTS.size[1]}`);
document.getElementById("title").firstChild.textContent = VARIANTS.ask || "Variants";
function say(summary, data, button) {
  if (window.HerdrKit && HerdrKit.send) { HerdrKit.send(summary, data); if (button) button.textContent = "Sent"; return; }
  if (window.herdr && herdr.send && herdr.send(summary, data)) { if (button) button.textContent = "Sent"; return; }
  const failed = () => window.prompt("Copy this for the agent:", summary);
  if (!navigator.clipboard) return failed();
  navigator.clipboard.writeText(summary).then(() => { if (button) button.textContent = "Copied"; }, failed);
}
const about = (v) => `variant ${v.id} ("${v.title}")${VARIANTS.ask ? ` of "${VARIANTS.ask}"` : ""}. The variants are in ${VARIANTS.dir}`;
const pick = (v, button) => say(`Apply ${about(v)}.`, { variant: v.id, dir: VARIANTS.dir }, button);
const tryLive = (v, button) => say(`Open ${about(v)} live: moonframe variants try ${VARIANTS.dir} ${v.key}`, { try: v.id, dir: VARIANTS.dir }, button);
function picture(v, cls) {
  const file = src(v);
  if (!file) { const box = document.createElement("div"); box.className = "vf-missing"; box.textContent = "Not drawn: see the agent's output"; return box; }
  const img = document.createElement("img"); img.className = cls; img.alt = `${v.id} ${v.title}`; img.src = file; img.loading = "lazy";
  return img;
}
function tiles() {
  grid.replaceChildren();
  VARIANTS.variants.forEach((v, index) => {
    const tile = document.createElement("section");
    tile.className = "vf-tile"; tile.dataset.index = index; tile.hidden = state.hidden.has(v.id);
    const head = document.createElement("div"); head.className = "vf-head";
    const x = document.createElement("button"); x.className = "vf-x"; x.textContent = "✕"; x.title = "Hide this one";
    x.onclick = (event) => { event.stopPropagation(); state.hidden.add(v.id); tile.hidden = true; count(); };
    const letter = document.createElement("span"); letter.className = "vf-letter"; letter.textContent = v.id;
    const name = document.createElement("span"); name.className = "vf-name"; name.textContent = v.title;
    const button = document.createElement("button"); button.className = "vf-pick"; button.textContent = "Pick";
    button.onclick = (event) => { event.stopPropagation(); pick(v, button); };
    head.append(x, letter, name, button);
    tile.append(head, picture(v, "vf-shot"));
    if (v.note) { const note = document.createElement("div"); note.className = "vf-note"; note.textContent = v.note; tile.append(note); }
    tile.onclick = () => zoom(index);
    grid.append(tile);
  });
  const more = document.createElement("button"); more.className = "vf-more"; more.textContent = "+"; more.title = "Ask for more like the ones showing";
  more.onclick = () => {
    const kept = VARIANTS.variants.filter((v) => !state.hidden.has(v.id)).map((v) => v.id);
    say(`Make more variants${VARIANTS.ask ? ` of "${VARIANTS.ask}"` : ""} like ${kept.join(", ")}, in ${VARIANTS.dir}`, { more: kept, dir: VARIANTS.dir });
  };
  grid.append(more);
  count();
}
function count() {
  const shown = VARIANTS.variants.filter((v) => !state.hidden.has(v.id)).length;
  document.getElementById("count").textContent = `${shown} of ${VARIANTS.variants.length}`;
}
const box = document.getElementById("zoom");
function zoom(index) {
  state.at = index; const v = VARIANTS.variants[index];
  document.getElementById("zoom-title").textContent = `${v.id} · ${v.title}`;
  document.getElementById("zoom-note").textContent = v.note || "";
  document.getElementById("zoom-big").replaceChildren(picture(v, ""));
  document.getElementById("zoom-pick").textContent = "Pick";
  document.getElementById("zoom-try").textContent = "Try live";
  box.hidden = false;
}
function step(by) {
  const shown = VARIANTS.variants.map((v, i) => i).filter((i) => !state.hidden.has(VARIANTS.variants[i].id));
  if (!shown.length) return;
  const at = shown.indexOf(state.at);
  zoom(shown[(at + by + shown.length) % shown.length]);
}
document.getElementById("zoom-close").onclick = () => { box.hidden = true; state.at = -1; };
document.getElementById("zoom-prev").onclick = () => step(-1);
document.getElementById("zoom-next").onclick = () => step(1);
document.getElementById("zoom-pick").onclick = (event) => pick(VARIANTS.variants[state.at], event.target);
document.getElementById("zoom-try").onclick = (event) => tryLive(VARIANTS.variants[state.at], event.target);
box.onclick = (event) => { if (event.target === box) document.getElementById("zoom-close").click(); };
document.addEventListener("keydown", (event) => {
  if (box.hidden) return;
  if (event.key === "Escape") document.getElementById("zoom-close").click();
  if (event.key === "ArrowRight") step(1);
  if (event.key === "ArrowLeft") step(-1);
});
document.getElementById("search").oninput = (event) => {
  const words = event.target.value.toLowerCase();
  grid.querySelectorAll(".vf-tile").forEach((tile) => {
    const v = VARIANTS.variants[tile.dataset.index];
    const text = `${v.id} ${v.title} ${v.note || ""}`.toLowerCase();
    tile.hidden = state.hidden.has(v.id) || (words && !text.includes(words));
  });
};
document.querySelectorAll("[data-look]").forEach((button) => {
  button.onclick = () => {
    state.look = button.dataset.look;
    document.querySelectorAll("[data-look]").forEach((other) => other.setAttribute("aria-pressed", String(other === button)));
    tiles(); if (state.at >= 0) zoom(state.at);
  };
});
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (state.look === "auto") tiles(); });
// While `moonframe variants watch` runs it rewrites stamp.txt: redraw then.
setInterval(() => {
  fetch(`stamp.txt?${Date.now()}`).then((reply) => reply.ok ? reply.text() : null).then((stamp) => {
    if (stamp && stamp.trim() !== state.stamp) { state.stamp = stamp.trim(); tiles(); if (state.at >= 0) zoom(state.at); }
  }).catch(() => {});
}, 1500);
tiles();
"#;

/// Writes `index.html` and `stamp.txt` into the shots folder.
pub(super) fn write(spec: &Spec, tiles: &[Tile], stamp: &str) -> Result<PathBuf, String> {
    let out = spec.shots();
    let variants: Vec<serde_json::Value> = tiles
        .iter()
        .map(|tile| {
            serde_json::json!({
                "id": tile.letter.to_string(),
                "key": tile.key,
                "title": tile.name,
                "note": tile.note,
                "light": tile.light,
                "dark": tile.dark,
            })
        })
        .collect();
    let data = serde_json::json!({
        "ask": spec.ask,
        "dir": spec.dir.display().to_string(),
        "size": [spec.size.0, spec.size.1],
        "stamp": stamp,
        "variants": variants,
    });
    // `</script>` in a string would end the script early.
    let data = data.to_string().replace("</", "<\\/");
    let title = escape(spec.ask.as_deref().unwrap_or("Variants"));
    let html = format!(
        r#"<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<link rel="stylesheet" href="/.herdr/kit.css">
<script src="/.herdr/kit.js"></script>
<style>{STYLE}</style>
<body class="hk">
<header class="vf-top">
<h1 id="title">Variants<span class="vf-count" id="count"></span></h1>
<div class="vf-seg">
<button data-look="auto" aria-pressed="true">Auto</button>
<button data-look="light" aria-pressed="false">Light</button>
<button data-look="dark" aria-pressed="false">Dark</button>
</div>
<input id="search" type="search" placeholder="Search variants">
</header>
<main class="vf-grid" id="grid"></main>
<div class="vf-zoom" id="zoom" hidden>
<div class="vf-bar"><strong id="zoom-title"></strong>
<button id="zoom-prev" title="Previous (←)">‹</button><button id="zoom-next" title="Next (→)">›</button>
<button id="zoom-try">Try live</button><button id="zoom-pick">Pick</button><button id="zoom-close" title="Back to all (Esc)">Done</button></div>
<div class="vf-big" id="zoom-big"></div>
<p id="zoom-note"></p>
</div>
<script>const VARIANTS = {data};{SCRIPT}</script>
"#
    );
    std::fs::create_dir_all(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    let page = out.join("index.html");
    std::fs::write(&page, html).map_err(|error| format!("{}: {error}", page.display()))?;
    write_stamp(&out, stamp)?;
    Ok(page)
}

/// Tells an open page its pictures changed.
pub(super) fn write_stamp(out: &Path, stamp: &str) -> Result<(), String> {
    let path = out.join("stamp.txt");
    std::fs::write(&path, stamp).map_err(|error| format!("{}: {error}", path.display()))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use {super::*, crate::variants::spec::Spec};

    #[test]
    fn the_page_lists_each_tile_and_cannot_be_closed_early() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        std::fs::write(
            dir.path().join("variants.toml"),
            "ask = \"a <bar>\"\n[[variant]]\nname = \"Now\"\n",
        )
        .map_err(|error| error.to_string())?;
        let spec = Spec::read(dir.path())?;
        let tiles = [Tile {
            letter: 'A',
            key: "a".into(),
            name: "Pills </script>".into(),
            note: None,
            light: Some("a.png".into()),
            dark: None,
        }];
        let page = write(&spec, &tiles, "1")?;
        let html = std::fs::read_to_string(page).map_err(|error| error.to_string())?;
        assert!(html.contains("<title>a &lt;bar&gt;</title>"));
        assert!(html.contains(r#""light":"a.png""#));
        assert_eq!(html.matches("</script>").count(), 2, "{html}");
        assert!(spec.shots().join("stamp.txt").is_file());
        Ok(())
    }
}
