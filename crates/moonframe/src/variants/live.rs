//! The Variants tab in the user's own window: a throwaway mod in their
//! folder, `mods/variants`, that shows the pictures through the
//! `variant-grid` component. The pictures are copied into the image cache,
//! where a mod may show them, under names new on each draw so the window
//! never shows an old one it kept.

use {
    super::{runs, spec::Spec},
    crate::paths,
    std::path::{Path, PathBuf},
};

/// The line of the mod that [`closing`] flips.
const DONE_FALSE: &str = "\nlocal DONE = false\n";

/// The mod's file in `own`.
pub(super) fn mod_file(own: Option<&Path>) -> Result<PathBuf, String> {
    let own = own.ok_or("the Variants tab lives in the user's folder: drop --no-user")?;
    Ok(own.join("mods").join("variants").join("main.luau"))
}

/// Where this folder's pictures are copied for the window to show.
fn cache_for(spec: &Spec) -> PathBuf {
    paths::images()
        .join("variants")
        .join(super::folder_key(&spec.dir))
}

/// A Luau string literal of `text`.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {},
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Copies the drawn pictures into the image cache, `round` in their names,
/// and returns each variant's light and dark one, in order.
fn copy_shots(spec: &Spec, round: &str) -> Result<Vec<[Option<PathBuf>; 2]>, String> {
    let cache = cache_for(spec);
    // Pictures of an earlier round go: the mod names only this one's.
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).map_err(|error| format!("{}: {error}", cache.display()))?;
    let copy = |variant: &super::spec::Variant, look: &str| -> Result<Option<PathBuf>, String> {
        let drawn = spec.shots().join(runs::png_name(variant, look));
        if !drawn.is_file() {
            return Ok(None);
        }
        let copy = cache.join(format!("{}-{look}-{round}.png", variant.key()));
        std::fs::copy(&drawn, &copy).map_err(|error| format!("{}: {error}", copy.display()))?;
        Ok(Some(copy))
    };
    spec.variants
        .iter()
        .map(|variant| Ok([copy(variant, "light")?, copy(variant, "dark")?]))
        .collect()
}

/// Writes the mod for `spec`'s pictures; the window loads it and brings up
/// its tab. `round` is new on each call, so the tab comes back after the
/// user closed it.
pub(super) fn open(spec: &Spec, own: Option<&Path>, round: &str) -> Result<PathBuf, String> {
    let file = mod_file(own)?;
    let images = copy_shots(spec, round)?;
    let path = |image: &Option<PathBuf>| {
        image.as_ref().map_or("nil".to_owned(), |image| {
            quoted(&image.display().to_string())
        })
    };
    let mut variants = String::new();
    for (variant, [light, dark]) in spec.variants.iter().zip(images) {
        variants.push_str(&format!(
            "\t{{ id = {}, key = {}, title = {}, note = {}, image = {}, image_dark = {} }},\n",
            quoted(&variant.letter.to_string()),
            quoted(&variant.key()),
            quoted(&variant.name),
            variant.note.as_deref().map_or("nil".to_owned(), quoted),
            path(&light),
            path(&dark),
        ));
    }
    let source = source(spec, &variants, round, false);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    std::fs::write(&file, source).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(file)
}

fn source(spec: &Spec, variants: &str, round: &str, done: bool) -> String {
    let ask = spec.ask.as_deref().map_or("nil".to_owned(), quoted);
    let dir = quoted(&spec.dir.display().to_string());
    let round = quoted(round);
    let (width, height) = spec.size;
    format!(
        r#"-- Written by `moonframe variants open {dir}`: run it again after a change,
-- never edit this file. `moonframe variants close` takes it away.
local grid = use "variant-grid"

local ASK = {ask}
local DIR = {dir}
local SIZE = {{ {width}, {height} }}
local ROUND = {round}
local VARIANTS = {{
{variants}}}
local DONE = {done}

return mod {{
	title = "Variants",
	tab = {{ title = "Variants", icon = "layout-grid" }},

	init = function(previous, props)
		local state = previous or {{}}
		state.hidden = state.hidden or {{}}
		-- Only the mod in its own place opens and closes the tab; the tab
		-- itself is an instance, which gets props.
		if props ~= nil then
			return state
		elseif DONE then
			return state, {{ {{ to = "shell", msg = {{ close_tab = "mod:variants" }} }} }}
		elseif state.round ~= ROUND then
			return {{ round = ROUND, hidden = {{}} }}, {{ {{ to = "shell", msg = {{ open_tab = "mod:variants" }} }} }}
		end
		return state
	end,

	update = function(state, msg)
		if type(msg) ~= "table" or msg.grid == nil then
			return state
		end
		if msg.grid == "measure" then
			if msg.width == state.width then
				return nil
			end
			local next = table.clone(state)
			next.width = msg.width
			return next
		end
		local next = table.clone(state)
		if msg.grid == "zoom" then
			next.zoomed = msg.index
		elseif msg.grid == "close" then
			next.zoomed = nil
		elseif msg.grid == "step" and state.zoomed then
			local count = #VARIANTS
			local at = state.zoomed
			for _ = 1, count do
				at = (at - 1 + msg.by) % count + 1
				if not state.hidden[VARIANTS[at].id] then
					break
				end
			end
			next.zoomed = at
		elseif msg.grid == "hide" then
			next.hidden = table.clone(state.hidden)
			next.hidden[msg.id] = true
		elseif msg.grid == "show-all" then
			next.hidden = {{}}
		elseif msg.grid == "try" then
			return next, {{ {{ to = "app:variants", msg = {{ try = DIR, variant = msg.key }} }} }}
		end
		return next
	end,

	view = function(state, app)
		return grid {{
			ask = ASK,
			dir = DIR,
			size = SIZE,
			variants = VARIANTS,
			width = state.width,
			measure = {{ grid = "measure" }},
			zoomed = state.zoomed,
			hidden = state.hidden,
			dark = app.dark,
		}}
	end,
}}
"#
    )
}

/// Whether the Variants tab's mod in `own` is one [`open`] wrote for the
/// variants folder `dir`: what a request from the tab may open.
pub(super) fn wrote_for(own: Option<&Path>, dir: &Path) -> bool {
    let Ok(file) = mod_file(own) else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    let line = format!("\nlocal DIR = {}\n", quoted(&dir.display().to_string()));
    text.starts_with("-- Written by `moonframe variants open") && text.contains(&line)
}

/// The mod `text` with its tab closing; `None` when no mod [`open`] wrote.
pub(super) fn closing(text: &str) -> Option<String> {
    let at = text.rfind(DONE_FALSE)?;
    let mut out = text.to_owned();
    out.replace_range(at..at + DONE_FALSE.len(), "\nlocal DONE = true\n");
    Some(out)
}

/// Closes the tab through its mod, waits for the window to see that, then
/// removes the mod and its pictures.
pub(super) fn close(own: Option<&Path>) -> Result<(), String> {
    let file = mod_file(own)?;
    let Ok(text) = std::fs::read_to_string(&file) else {
        println!("no Variants tab to close");
        return Ok(());
    };
    let closing = closing(&text).ok_or_else(|| {
        format!(
            "{}: not a mod `moonframe variants open` wrote; remove its folder by hand",
            file.display()
        )
    })?;
    std::fs::write(&file, closing).map_err(|error| format!("{}: {error}", file.display()))?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    if let Some(dir) = file.parent() {
        std::fs::remove_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    let _ = std::fs::remove_dir_all(paths::images().join("variants"));
    println!("closed the Variants tab and removed its mod");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_flips_the_mods_own_flag() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        std::fs::write(
            dir.path().join("variants.toml"),
            "ask = \"say \\\"hi\\\"\"\n[[variant]]\nname = \"Now\"\n",
        )
        .map_err(|error| error.to_string())?;
        let spec = Spec::read(dir.path())?;
        let open = source(&spec, "", "r1", false);
        assert!(open.contains(r#"local ASK = "say \"hi\"""#), "{open}");
        assert_eq!(
            closing(&open).as_deref(),
            Some(source(&spec, "", "r1", true).as_str())
        );
        assert!(closing("return {}").is_none());
        // Only the folder the tab was written for may be opened from it.
        let own = dir.path().join("user");
        let file = mod_file(Some(&own))?;
        std::fs::create_dir_all(file.parent().ok_or("no folder")?)
            .map_err(|error| error.to_string())?;
        std::fs::write(&file, &open).map_err(|error| error.to_string())?;
        assert!(wrote_for(Some(&own), &spec.dir));
        assert!(!wrote_for(Some(&own), Path::new("/elsewhere")));
        assert!(!wrote_for(None, &spec.dir));
        Ok(())
    }
}
