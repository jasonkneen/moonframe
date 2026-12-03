-- Cutaway's shell: a title bar with the edit's name, the layout switch,
-- undo and the sparkles (Make it yours: ask an agent to change this app),
-- and the regions each layout places.
--
-- Talk: the assistant beside the preview and its shots, a compact
-- timeline under them. Edit: the media bin, the preview and the assistant
-- side by side over a taller timeline. View > Talk and View > Edit (⌘1, ⌘2)
-- switch them; the mods are the same, only where they go changes.

local segmented = use "segmented"
local icon_button = use "icon-button"

type Layout = "talk" | "edit"

local LAYOUTS: { { id: Layout, label: string, icon: string, key: string } } = {
	{ id = "talk", label = "Talk", icon = "message-circle", key = "secondary-1" },
	{ id = "edit", label = "Edit", icon = "sliders-horizontal", key = "secondary-2" },
}

local function view_menu(): { any }
	local items: { any } = {}
	for _, layout in LAYOUTS do
		table.insert(items, { label = layout.label, msg = { layout = layout.id }, shortcut = layout.key, checked = { layout = layout.id } })
	end
	table.insert(items, "-")
	table.insert(items, { label = "Fit Timeline", msg = "fit", to = "timeline", shortcut = "secondary-0" })
	table.insert(items, { label = "Zoom In", msg = "zoom-in", to = "timeline", shortcut = "secondary-=" })
	table.insert(items, { label = "Zoom Out", msg = "zoom-out", to = "timeline", shortcut = "secondary--" })
	return items
end

local MENUS: { { title: string, items: { any } } } = {
	{ title = "File", items = {
		{ label = "New Edit", msg = { new = { name = "Untitled" } }, to = "provider:edit" },
		{ label = "Open…", msg = "open", to = "bin", shortcut = "secondary-o" },
		{ label = "Open the Sample Edit", msg = "sample", to = "bin" },
		"-",
		{ label = "Import Media…", msg = "import", to = "bin", shortcut = "secondary-i" },
		"-",
		{ label = "Save", msg = { save = true }, to = "provider:edit", shortcut = "secondary-s" },
		{ label = "Save As…", msg = "save-as", to = "bin", shortcut = "secondary-shift-s" },
	} },
	{ title = "Edit", items = {
		{ label = "Undo", msg = { undo = true }, to = "provider:edit", shortcut = "secondary-z" },
		{ label = "Redo", msg = { redo = true }, to = "provider:edit", shortcut = "secondary-shift-z" },
	} },
	{ title = "View", items = view_menu() },
	{ title = "Timeline", items = {
		{ label = "Split at Playhead", msg = "split", to = "timeline" },
		{ label = "Blade Tool", msg = { tool = "blade" }, to = "timeline" },
		{ label = "Select Tool", msg = { tool = "select" }, to = "timeline" },
		"-",
		{ label = "Snapping", msg = "snap", to = "timeline" },
	} },
	{ title = "Window", items = {
		{ label = "Minimize", command = "minimize", shortcut = "secondary-m" },
		{ label = "Zoom", command = "maximize" },
	} },
}

type State = {
	layout: Layout,
}

local function title_bar(state: State, app: any)
	local edit = app.edit
	local doc = edit and edit.document
	local name = (doc and doc.name ~= "" and doc.name) or "Untitled"
	local seconds = (edit and edit.duration) or 0
	local detail = string.format("%d:%02d · %s fps", math.floor(seconds / 60), math.floor(seconds % 60), tostring(doc and doc.fps or 25))
	if edit and edit.dirty and not edit.path then
		detail ..= " · not saved"
	end
	local options: { any } = {}
	for _, layout in LAYOUTS do
		table.insert(options, { id = layout.id, label = layout.label, icon = layout.icon })
	end
	return ui.row {
		height = 48,
		shrink = false,
		align = "center",
		gap = "small",
		drag = true,
		class = "titlebar",
		ui.icon { "clapperboard", tone = "accent" },
		ui.text { name, weight = "semibold", truncate = true },
		ui.text { detail, tone = "muted", size = "small" },
		ui.spacer(),
		segmented { small = true, selected = state.layout, options = options, event = "layout" },
		ui.spacer(),
		icon_button {
			icon = "undo-2",
			size = "small",
			disabled = not (edit and edit.can_undo),
			tooltip = (edit and edit.undo_label) and `Undo {edit.undo_label}` or "Undo",
			msg = { undo = true },
			to = "provider:edit",
		},
		icon_button {
			icon = "redo-2",
			size = "small",
			disabled = not (edit and edit.can_redo),
			tooltip = (edit and edit.redo_label) and `Redo {edit.redo_label}` or "Redo",
			msg = { redo = true },
			to = "provider:edit",
		},
		ui.button { "Export", icon = "upload", small = true, variant = "primary", disabled = true, msg = "export" },
		-- Make it yours: the built-in feedback mod's sparkles.
		ui.mount "feedback",
	}
end

local function talk()
	return ui.vsplit {
		id = "talk",
		ui.pane {
			ui.hsplit {
				id = "talk-top",
				ui.pane { size = 520, min = 360, max = 760, class = "panel-left", ui.region "assistant" },
				ui.pane {
					min = 420,
					ui.column { grow = true, gap = "none", ui.region "preview", ui.row { height = 150, shrink = false, gap = "none", ui.region "shots" } },
				},
			},
		},
		ui.pane { size = 300, min = 160, max = 480, fixed = true, class = "timeline-pane", ui.region "timeline" },
	}
end

local function edit()
	return ui.vsplit {
		id = "edit",
		ui.pane {
			ui.hsplit {
				id = "edit-top",
				ui.pane { size = 300, min = 220, max = 460, fixed = true, class = "panel-left", ui.region "bin" },
				ui.pane { min = 420, ui.region "preview" },
				ui.pane { size = 360, min = 280, max = 560, fixed = true, class = "panel-right", ui.region "assistant" },
			},
		},
		ui.pane { size = 340, min = 160, max = 600, fixed = true, class = "timeline-pane", ui.region "timeline" },
	}
end

return mod<<State>> {
	window = { titlebar = "hidden", traffic_lights = { x = 16, y = 24 }, size = { width = 1440, height = 900 } },

	about = {
		version = "0.1",
		description = "An agent-first video editor: tell an agent what you want, and it cuts it on a timeline you can always change by hand.",
		website = "https://github.com/moonframehq/moonframe",
		copyright = "MIT licensed",
	},

	menus = MENUS,

	init = function(previous)
		return previous or { layout = "talk" }
	end,

	update = function(state, msg)
		if type(msg) == "table" and (msg.layout == "talk" or msg.layout == "edit") then
			state.layout = msg.layout
		elseif type(msg) == "table" and (msg.select == "talk" or msg.select == "edit") then
			state.layout = msg.select
		end
	end,

	view = function(state, app)
		return ui.column {
			grow = true,
			gap = "none",
			title_bar(state, app),
			if state.layout == "edit" then edit() else talk(),
		}
	end,
}
