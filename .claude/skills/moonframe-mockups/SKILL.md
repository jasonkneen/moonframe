---
name: moonframe-mockups
description: Show the user ideas for a UI before building anything, so they can pick one (or ask for more) first, as mockups drawn with Moonframe's own components, or as whole-app variants (versions of the real app, each drawn as it runs, in a grid of tiles like a browser's tab overview). Use when the user asks for ideas, options, mockups, variants, variations ("give me 10 variations"), alternatives, versions side by side, "a few ways to", "what could X look like", "show me before you change it", or to compare branches or worktrees of an app, for any UI in Moonframe (a panel, sidebar, status bar, dialog, card, a whole mod's look, a whole app), for a screen or app not built yet on Moonframe, in the starter app or in an app running as a profile. Shows them in a Sheprd browser tab when running in Herdr, and in a tab of the user's window. Not for a change the user has already described exactly: make that with the moonframe skill.
---

# Mockups and variants: ideas before a change

The user wants to see options before saying yes to one. Two ways to show
them; pick by what changes:

| The ideas change | Use | Shown as |
| --- | --- | --- |
| one piece of UI: a card, a row, a status bar, a dialog | **mockups** (sections 1 to 6) | live components, side by side |
| the app as a whole: layout, shell, several mods, style.luau, or many ideas at once ("10 variations") | **variants** (section 7) | a picture of the real app per variant, in a grid of tiles |
| two branches or worktrees of the same app | **variants**, with `app = "PATH"` | the same grid |

When unsure, mockups for one element, variants for anything the user would
judge by looking at the whole window.

## Mockups

Write the ideas
as **one Luau file** built from the components Moonframe already has,
let `moonframe mockup` check and draw it, and wait for their pick. Only
then build the real thing, with the **moonframe** skill (or
**moonframe-apps** for a new app). Because the mockup is real Luau on
real components, the picked variant's `body` is already most of the code.

## 1. Read before drawing

- The thing the user means: the mod and the lines that draw it. If they
  say "this" or "here", read `~/.cache/moonframe/selection.md` (see the
  moonframe skill, "Here: the user's selection").
- The **moonframe-components** skill. Build variants only from components
  and `ui.*` elements listed there, so the picked one is cheap to make
  real. `mockup check` rejects a component or class that does not exist.
- `style.luau` (the app's and the user's), to use its classes and colors
  rather than inventing new ones.

## 2. Write the mockup file

Somewhere that is not the app: a `design/` folder in the project, or the
scratchpad. Never `app/` or the real mod. One file per ask:

```lua
-- Mockups for: a busier status bar.
local meter = use "meter"

return {
	ask = "a busier status bar", -- shown on top and quoted in the pick
	width = 520,                 -- about the size the real thing gets
	-- height = 40,              -- unset: each PNG is as tall as it draws
	variants = {
		{ name = "Now", note = "Today's bar, for comparison.",
		  body = ui.row { gap = "small", ui.text "main" } },
		{ name = "Pills", note = "Each value in a pill; busier but scannable.",
		  body = ui.row { gap = "small", ui.badge "main", ui.badge "+3" } },
		{ name = "Meters", note = "CPU and memory as bars; costs width.",
		  -- A function gets `app`, for live provider data.
		  body = function(app)
			  local cpu = app.system and app.system.cpu or 0.42 -- demo data while nil
			  return ui.row { gap = "small", meter { value = cpu, label = "CPU" } }
		  end },
	},
}
```

- `body` is an element, a list of elements, or `function(app)` returning
  either. A variant may set its own `width` and `height`.
- Make **two to four that really differ**: a different layout, density or
  idea, not three paddings. Name each in two or three words; the `note`
  says in one line what it tries and what it gives up.
- Put **the current one first** ("Now") when changing something that
  exists, so the others read against it.
- Use **real pieces and real sizes**: the components and classes the real
  mod would use, `app.<provider>` data where it is there (labelled demo
  data while it is nil), and about 280 wide for a sidebar, 500 or more for
  a status bar or dialog.
- Keep it **inert**: no sends to providers or other mods (no commits,
  pushes or installs), and ids prefixed `mockup-` on terminals, browsers,
  inputs and instances.

## 3. Check it

```sh
moonframe mockup check FILE     # the installed app
moonframe --profile NAME mockup check FILE   # an app running as a profile
just mockup check FILE          # in the moonframe repository
```

Every problem is printed against the file's own line numbers. Fix them
all before showing anything.

## 4. Show it

**In Herdr** (`HERDR_ENV=1`), draw PNGs and open them in a Sheprd tab:

```sh
just mockup page FILE --open    # in the moonframe repository
```

This renders each variant headless, in light and dark, to
`<file's folder>/<name>.mockup/` (`--out DIR` to change it), writes an
`index.html` there on Sheprd's mockup kit, and opens it beside your
terminal. **Pick** sends the choice to you, and **Annotate** lets the user
mark what to change. Their reply arrives as your next prompt (see the
herdr-gpui-browser skill). From an SSH host Sheprd cannot open local
files: serve the folder (`python3 -m http.server 8000` in it) and run
`herdr-gpui browser open localhost:8000`.

Drawing PNGs needs a build with the `capture` feature, which `just mockup`
uses. An installed `moonframe` without it says so; use the live tab then.
`just mockup render FILE` writes the PNGs alone, which you can read to look
at your own work before showing it.

**Otherwise**, show the variants live in a tab of the user's own window:

```sh
moonframe mockup open FILE      # writes mods/mockup in the user's folder
```

The window loads it and brings up a **Mockups** tab with A, B, C. **Pick**
copies the choice for the user to paste back. Run `open` again after each
edit to the file.

Then tell the user briefly: one line per variant, and that they can pick,
or just say "B", "B with A's header" or "more like C". Then stop and wait.
Don't change anything real before they pick.

## 5. Iterate

- "More like C", "mix A and B": add variants to the same file (D, E) and
  keep the earlier ones, so the letters stay stable. Drop the ones they
  rule out.
- A new ask: a new file.

## 6. Apply the pick

1. Make the picked variant real in the target mod, with the moonframe
   skill (`app/` in this repository, `~/.config/moonframe` for the
   installed app), reusing its `body` code. For a new app, scaffold it
   with the moonframe-apps skill and move the body into its first mod.
2. `just check` (or `moonframe --check`).
3. If a live tab is open, run `moonframe mockup close`. It closes the tab
   first, then removes `mods/mockup`. Never delete that folder by hand:
   the tab would be left saying its mod is gone.
4. Say what changed and where. Delete the mockup file and its `.mockup`
   folder unless the user wants to keep them.

Do the same when the user drops the idea ("none of these", "never
mind"): `moonframe mockup close` if a tab is open, and change nothing
else.

## 7. Variants: versions of the whole app

A variant is the real app with **only the files it changes** laid over it:
a folder per variant, laid out like the app's folder. Each runs as the
real app, with its providers and data; nothing of the user's state is read
or written, and terminals are only the run's own shells.

**Show them live** (the default): `variants show DIR` opens every variant
as the real app in a window of its own, all in a grid over the screen like
a browser's tab overview, each zoomed out to show its whole size. They are
real and clickable, and reload as their files change. In one: ⌘= and ⌘−
zoom it, ⇧⌘= and ⇧⌘− zoom them all, ⌘0 fits it back, ⇧⌘↩ shows it on the
whole screen at 100%. `variants close` closes them. Any build can do this.

**As pictures**, to share or to show in Sheprd: `variants page DIR --open`
draws each in light and dark into a grid of tiles (a click zooms one, with
**Pick**, **Try live** and **More like these**); `variants open DIR` shows
the same in a Variants tab. Drawing needs a build with `capture`.

The sparkles' "Make it yours" window has a **Build variants** button: it
starts an agent on the element the user picked with Inspect (or what they
wrote) with these steps, and the agent shows them live with `variants
show`. An agent started that way runs the commands as the app's check
command does: the same executable and folders, `variants ...` after them.

### Write them

```sh
moonframe variants new design/<what>.variants --count 10 --ask "a denser sidebar"
```

makes `variants.toml` and the folders `a/` to `j/`. Then, for each variant:

```text
design/sidebar.variants/
  variants.toml      ask, size, and one [[variant]] per version, in order
  a/                 empty: the app as it is ("Now"), to compare against
  b/mods/sidebar/main.luau     a copy of the real file, changed
  c/style.luau                 merged over the app's, as the user's is
  c/mods/sidebar/main.luau
  d/components/row.luau        replaces the component by name
  ...
```

```toml
ask = "a denser sidebar"
size = [1280, 800]         # the window each variant is drawn at
# delay = 2500             # ms to wait for providers before drawing

[[variant]]
name = "Now"
note = "The app as it is."

[[variant]]
name = "Two lines"
note = "Title and branch per row; fits 30% more."
# folder = "b"             # the default: the variant's letter

[[variant]]
name = "Branch feat/rail"
note = "The rail from the other worktree."
app = "../../../worktree-rail/app"            # another checkout's app folder
# binary = "../../../worktree-rail/target/debug/moonframe"   # its own build, for Rust changes
```

- Copy the real files into the variant's folder and change the copies;
  never touch the real ones. A variant's `main.luau` replaces the shell and
  its `style.luau` merges over the app's (so it holds only the rules it
  changes). A mod or provider replaces the one of the same name **whole**:
  copy its entire folder, not only the file you change. A component
  replaces the one of the same name.
- Make them **really differ**: when asked for 10, give 10 ideas (layout,
  density, hierarchy, color, what shows at all), not one idea at 10
  paddings. Name each in two or three words and say in the `note` what it
  tries and what it gives up.
- Keep **"Now" first** when changing something that exists.
- Keep them **inert**, as mockups: no sends that commit, push, install or
  post, since each runs the app's real providers.
- For a profile's app, put `--profile NAME` before `variants`: each runs
  that app. For an app on the library, its own executable.

### Check, draw, show

```sh
just variants check design/sidebar.variants   # in the moonframe repository
moonframe variants check DIR                  # the installed app (or --profile NAME first)
```

Fix every problem it lists against a variant (problems every variant has
are the app's own). Then show them:

```sh
moonframe variants show DIR     # live, the real app in a grid of windows
just variants page DIR --open   # pictures in a Sheprd tab, beside your terminal
just variants open DIR          # pictures in a Variants tab of the user's window
```

Live is what the user asked for when they want to use and zoom the
variants; pictures when they want to compare at a glance or share them.
Drawing pictures needs a build with the `capture` feature,
which `just variants` makes; an installed `moonframe` without it says so.
`--only b,c` draws only those, `--light` or `--dark` one appearance,
`--jobs N` how many run at once. Read a few of `DIR/shots/*.png` yourself
before showing them: a picture of an error or an empty window is a bug in
the variant, not an idea.

While iterating, run `just variants watch DIR` in a terminal of its own:
each variant whose files change is drawn again, and the open page and the
Variants tab follow.

Then tell the user one line per variant and that they can pick, hide tiles
they rule out, try one live, or ask for more like the ones left. Stop and
wait.

### Their answer

- **Pick** sends (in Sheprd) or copies "Apply variant D ...". Apply it:

  ```sh
  moonframe variants apply DIR d --dry-run   # where each file would go
  moonframe variants apply DIR d             # copies them over the app's
  ```

  Each file replaces the one the app reads now; a new file goes beside
  them, or `--into FOLDER` says where. A variant's `style.luau` is not
  copied (it merged over the app's): move its rules into the app's
  stylesheet by hand. A variant with `app` or `binary`
  is another checkout: merge that branch instead. Then `just check`.
- **Try live** opens that variant in a window of its own, to click around
  in: `moonframe variants try DIR d`. Edits to its folder show there live.
- **More like these** lists the tiles left showing: add new variants after
  the last letter (keep earlier letters stable), then draw `--only` them.
- When done: `moonframe variants close` if the Variants tab is open (never
  delete `mods/variants` by hand), and delete the variants folder unless
  the user wants to keep it.
