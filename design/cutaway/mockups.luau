-- Mockups for: Cutaway, an agent-first video editor (a demo app idea),
-- after superolly.app. Four screens drawn with Moonframe's components and
-- demo data: a 24-second kitchen vlog, no engine or provider yet.

local segmented = use "segmented"
local icon_button = use "icon-button"
local search = use "search-field"
local status_bar = use "status-bar"
local chat_message = use "chat-message"
local composer = use "composer"
local insight_note = use "insight-note"
local pill = use "pill"
local checkbox = use "checkbox"
local timeline = use "timeline"
local key_values = use "key-values"
local slider = use "slider"

-- Lists in a mockup mix optional fields; typed loosely for the checker.
local function loose(list: { any }): { any }
	return list
end

------------------------------------------------------------------------
-- Demo footage: "Sourdough, 6 a.m.", 24 s, 25 fps

local LENGTH = 24 -- seconds
local PLAYHEAD = 15.2

local SHOTS = {
	kitchen = "160deg, #2b1d14, #8a5a32",
	dough = "140deg, #3a2f25, #d9c7a6",
	oven = "150deg, #1f1208, #e0782c",
	window = "170deg, #1b2533, #7d93a8",
}

-- Each lane: { label, kind, clips = { { from, to, text } } }
local LANES = loose {
	{ id = "CC", label = "Captions", tone = "warning", clips = {
		{ 0.4, 2.0, "So this is" }, { 2.0, 3.6, "my 6 a.m. loaf." }, { 3.9, 5.8, "The starter's" },
		{ 5.8, 7.9, "three years old," }, { 8.4, 10.6, "fed last night" }, { 10.6, 12.4, "at ten." },
		{ 15.8, 18.0, "Twenty minutes in," }, { 18.0, 20.4, "you get the spring." }, { 20.8, 23.4, "That's the one." },
	} },
	{ id = "T1", label = "Titles", tone = "accent", clips = { { 1.6, 6.0, "Sourdough, 6 a.m." } } },
	{ id = "V2", label = "B-roll", tone = "#0ea5e9", clips = { { 6.2, 10.4, "Dough fold" }, { 14.2, 18.6, "Oven spring" } } },
	{ id = "V1", label = "Camera", tone = "#6366f1", clips = {
		{ 0, 8.2, "Kitchen · take 3" }, { 8.2, 15.4, "Kitchen · take 3" }, { 15.4, 24, "Kitchen · take 5" },
	} },
	{ id = "A1", label = "Voice", tone = "success", wave = true, clips = { { 0, 24, "" } } },
	{ id = "A2", label = "Music", tone = "muted-foreground", wave = true, ducked = true, clips = { { 0, 24, "Lo-fi bed" } } },
}

------------------------------------------------------------------------
-- Pieces

-- A still standing in for a frame: a gradient, with an optional caption.
local function frame(shot: string, opts: any?)
	local o = opts or {}
	return ui.column {
		width = o.width, height = o.height, grow = o.width == nil,
		justify = "end", align = "center", padding = "small",
		style = { gradient = SHOTS[shot], radius = o.radius or 6 },
		o.caption and ui.row {
			hug = true, padding = "none",
			style = { background = "#000000", radius = 3, padding = { 2, 6 } },
			ui.text { o.caption, size = "small", style = { color = "#ffffff" } },
		} or nil,
		o.label and ui.row {
			float = { at = "top-left", inset = 6 }, hug = true,
			style = { background = "#000000", radius = 4, padding = { 2, 6 } },
			ui.text { o.label, size = "small", style = { color = "#ffffff" } },
		} or nil,
	}
end

local function transport(time: string)
	return ui.row {
		gap = "small", align = "center",
		ui.text { time, style = { font = "mono", color = "warning" } },
		ui.spacer(),
		icon_button { icon = "skip-back", tooltip = "Previous edit", size = "small", msg = "prev" },
		icon_button { icon = "play", tooltip = "Play", size = "small", variant = "solid", msg = "play" },
		icon_button { icon = "skip-forward", tooltip = "Next edit", size = "small", msg = "next" },
		ui.spacer(),
		icon_button { icon = "volume-2", tooltip = "Volume", size = "small", msg = "volume" },
		icon_button { icon = "maximize", tooltip = "Full screen", size = "small", msg = "full" },
	}
end

-- A bar of pseudo-random levels, for a waveform drawn in a clip.
local function wave(width: number, tone: string, quiet: boolean?)
	local bars = {}
	local n = math.floor(width / 4)
	for i = 1, n do
		local t = i / n * LENGTH
		local speaking = not (t > 12.6 and t < 15.6)
		local level = (math.sin(i * 1.7) * 0.5 + 0.5) * (math.sin(i * 0.23) * 0.3 + 0.7)
		if quiet then
			level = speaking and 0.18 or 0.55
		elseif not speaking then
			level = 0.05
		end
		table.insert(bars, ui.column {
			width = 2, height = math.max(1, math.floor(level * 16)),
			style = { background = tone, radius = 1 },
		})
	end
	return ui.row { gap = "none", align = "center", justify = "between", grow = true, table.unpack(bars) }
end

local function clip(lane: any, c: any, pps: number, mark: string?)
	local w = math.floor((c[2] - c[1]) * pps)
	local bg = lane.tone .. "/28"
	local border = lane.tone .. "/60"
	if mark == "removed" then
		bg, border = "danger/18", "danger/70"
	elseif mark == "added" then
		bg, border = "success/22", "success/80"
	end
	return ui.row {
		width = w, height = 22, align = "center", padding = "none", gap = "small",
		style = { background = bg, border = true, border_color = border, radius = 4, padding = { 0, 5 }, clip = true },
		lane.wave and wave(w - 10, lane.tone .. "/80", lane.ducked) or nil,
		(not lane.wave) and ui.text { c[3], size = "small", truncate = true } or nil,
	}
end

local function lane_row(lane: any, pps: number, marks: any?)
	local children = {}
	local at = 0
	for i, c in lane.clips do
		if c[1] > at then
			table.insert(children, ui.row { width = math.floor((c[1] - at) * pps) })
		end
		table.insert(children, clip(lane, c, pps, marks and marks[lane.id .. i]))
		at = c[2]
	end
	return ui.row {
		gap = "none", align = "center", height = 26,
		ui.row {
			width = 96, gap = "small", align = "center", padding = "none",
			style = { padding = { 0, 8 } },
			ui.text { lane.id, size = "small", tone = "muted", style = { font = "mono" } },
			ui.text { lane.label, size = "small", truncate = true },
		},
		ui.row { gap = "none", grow = true, table.unpack(children) },
	}
end

local function ruler(pps: number)
	local ticks = {}
	for s = 0, LENGTH - 1, 2 do
		table.insert(ticks, ui.column {
			width = math.floor(2 * pps),
			style = { border = "left", border_color = "border", padding = { 0, 3 } },
			ui.text { string.format("0:%02d", s), size = "small", tone = "muted", style = { font = "mono" } },
		})
	end
	return ui.row { gap = "none", height = 20, ui.row { width = 96 }, table.unpack(ticks) }
end

-- The multitrack timeline: ruler, lanes and a playhead over them.
local function tracks(pps: number, lanes: { any }?, marks: any?)
	local rows = { ruler(pps) }
	for _, lane in lanes or LANES do
		table.insert(rows, lane_row(lane, pps, marks))
	end
	local x = 96 + PLAYHEAD * pps
	table.insert(rows, ui.column {
		float = { top = 0, left = x }, width = 2, height = 20 + 26 * #(lanes or LANES),
		style = { background = "warning" },
	})
	return ui.column { gap = "none", scroll = "x", table.unpack(rows) }
end

local function timeline_toolbar(extra: any?)
	return ui.row {
		gap = "small", align = "center", padding = "small",
		icon_button { icon = "undo-2", tooltip = "Undo", size = "small", msg = "undo" },
		icon_button { icon = "redo-2", tooltip = "Redo", size = "small", msg = "redo" },
		ui.divider(),
		icon_button { icon = "scissors", tooltip = "Split at playhead (S)", size = "small", msg = "split" },
		icon_button { icon = "trash-2", tooltip = "Ripple delete", size = "small", msg = "delete" },
		icon_button { icon = "magnet", tooltip = "Snap", size = "small", active = true, msg = "snap" },
		icon_button { icon = "flag", tooltip = "Marker (M)", size = "small", msg = "marker" },
		extra,
		ui.spacer(),
		icon_button { icon = "zoom-out", tooltip = "Zoom out", size = "small", msg = "zoom-out" },
		icon_button { icon = "zoom-in", tooltip = "Zoom in", size = "small", msg = "zoom-in" },
		ui.text { "00:00:15:05", style = { font = "mono", color = "accent" } },
	}
end

local function agent_picker(name: string, icon: string)
	return ui.row {
		gap = "small", align = "center", hug = true,
		style = { border = true, border_color = "border", radius = 999, padding = { 3, 10 } },
		ui.icon { icon },
		ui.text { name, size = "small" },
		ui.column { width = 7, height = 7, style = { background = "success", radius = 4 } },
	}
end

local function app_bar(mode: string)
	return ui.row {
		gap = "small", align = "center", padding = "small",
		style = { padding = { 6, 12 } },
		ui.icon { "clapperboard", tone = "accent" },
		ui.text { "Sourdough, 6 a.m.", weight = "semibold" },
		ui.text { "· 00:24 · 1920×1080 · 25 fps", tone = "muted", size = "small" },
		ui.spacer(),
		segmented { small = true, selected = mode, options = loose {
			{ id = "talk", label = "Talk", icon = "message-circle" },
			{ id = "edit", label = "Edit", icon = "sliders-horizontal" },
			{ id = "text", label = "Transcript", icon = "file-text" },
			{ id = "review", label = "Review", icon = "git-compare", count = 6 },
		} },
		ui.spacer(),
		icon_button { icon = "history", tooltip = "Drafts", size = "small", msg = "drafts" },
		ui.button { "Export", icon = "upload", small = true, variant = "primary", msg = "export" },
	}
end

local function footer()
	return status_bar {
		separators = true,
		left = loose {
			{ icon = "hard-drive", text = "Saved on this Mac" },
			{ icon = "cpu", text = "Proxy 540p · VideoToolbox" },
			{ icon = "audio-lines", text = "Transcribed locally · whisper" },
		},
		right = loose {
			{ icon = "film", text = "7 clips · 2.1 GB" },
			{ icon = "shield", text = "Agent sees: transcript + 6 stills", tone = "success", tooltip = "No video leaves this Mac" },
		},
	}
end

------------------------------------------------------------------------
-- A: Talk — a conversation, the cut it made, a compact timeline

local function edits_card()
	local rows = loose {
		{ "check", "Kept take 3 for the intro, take 5 for the end", "success" },
		{ "check", "Cut a false start and two long pauses  −3.4 s", "success" },
		{ "check", "Dough fold and oven spring over the narration", "success" },
		{ "check", "Title on the first wide shot", "success" },
		{ "loader-circle", "Ducking the music under your voice…", "accent" },
	}
	local items = {}
	for _, r in rows do
		table.insert(items, ui.row {
			gap = "small", align = "center",
			ui.icon { r[1], tone = r[3], spin = r[1] == "loader-circle" },
			ui.text { r[2], size = "small" },
		})
	end
	return ui.column {
		gap = "small", padding = "normal",
		style = { background = "muted-foreground/6", border = true, border_color = "border", radius = 8 },
		ui.row { gap = "small", align = "center",
			ui.text { "Draft 3", weight = "semibold", size = "small" },
			pill { label = "24.0 s from 27.4 s", tone = "accent" },
			ui.spacer(),
			ui.button { "Play draft", icon = "play", small = true, variant = "outline", msg = "play-draft" },
		},
		table.unpack(items),
	}
end

local function talk_view()
	local conversation = ui.column {
		grow = true, gap = "normal", padding = "large", scroll = true,
		chat_message { from = "user", text = "Here's this morning's bake. Make a 30-second short: hook first, show the dough, end on the oven spring. Caption me." },
		chat_message { author = "Claude Code", icon = "agent-claude",
			text = "I read the transcript and looked at a still every two seconds. Take 3 has the clean intro; take 5 has the best line about the spring. You stumble at 0:12, so I cut there.",
			edits_card(),
		},
		chat_message { from = "user", text = "Music's too loud when I talk." },
		chat_message { author = "Claude Code", icon = "agent-claude", text = "Bringing it down 14 dB under your voice, back up in the gap before the oven shot." },
	}
	local left = ui.column {
		grow = true, gap = "none",
		ui.row { padding = "normal", align = "center", gap = "small",
			ui.text { "Assistant", weight = "semibold" },
			ui.spacer(),
			agent_picker("Claude Code", "agent-claude"),
			icon_button { icon = "settings-2", tooltip = "What the agent may see", size = "small", msg = "privacy" },
		},
		ui.divider(),
		conversation,
		ui.column { padding = "normal",
			composer { id = "mockup-composer", agent = "Sourdough, 6 a.m.", icon = "clapperboard",
				placeholder = "Tell it what you want to make…", attach = "attach", send = "send", submit = "send",
				actions = { icon_button { icon = "mic", tooltip = "Talk (hold ⌥)", size = "small", msg = "talk" } } },
		},
	}
	local shots = {}
	for i, s in loose { { "kitchen", "00:00" }, { "dough", "00:06" }, { "oven", "00:14" }, { "kitchen", "00:15" } } do
		table.insert(shots, ui.column { gap = "small", grow = true,
			frame(s[1], { height = 64, radius = 5 }),
			ui.text { string.format("%02d  %s", i, s[2]), size = "small", tone = i == 3 and "accent" or "muted", style = { font = "mono" } },
		})
	end
	local right = ui.column {
		grow = true, gap = "normal", padding = "large",
		ui.text { "CURRENT DRAFT", size = "small" },
		frame("oven", { height = 300, caption = "you get the spring." }),
		transport("00:00:15:05 / 00:24"),
		ui.row { gap = "small", align = "center", ui.text { "Shots", weight = "semibold" }, ui.badge "4" },
		ui.row { gap = "small", table.unpack(shots) },
	}
	return ui.column {
		grow = true, gap = "none",
		app_bar("talk"),
		ui.divider(),
		ui.row { grow = true, gap = "none",
			ui.column { width = 560, border = "right", left },
			ui.column { grow = true, right },
		},
		ui.divider(),
		timeline_toolbar(),
		ui.column { padding = "small", tracks(42, { LANES[1], LANES[4], LANES[5] }) },
		footer(),
	}
end

------------------------------------------------------------------------
-- B: Edit — bin, program monitor, agent, the whole multitrack

local function bin_row(shot: string, name: string, meta: string, selected: boolean?)
	return ui.row {
		gap = "normal", align = "center", padding = "small", selected = selected,
		style = { radius = 6, padding = { 4, 6 } },
		frame(shot, { width = 64, height = 36, radius = 4 }),
		ui.column { gap = "none", grow = true,
			ui.text { name, size = "small", weight = "medium", truncate = true },
			ui.text { meta, size = "small", tone = "muted", truncate = true },
		},
	}
end

local function media_bin()
	return ui.column {
		grow = true, gap = "small",
		ui.column { padding = "small", segmented { small = true, grow = true, selected = "media", options = loose {
			{ id = "media", label = "Media", icon = "film" },
			{ id = "audio", label = "Audio", icon = "music" },
			{ id = "text", label = "Text", icon = "type" },
			{ id = "color", label = "Color", icon = "palette" },
		} } },
		ui.column { gap = "small", padding = "small",
			search { id = "mockup-bin", placeholder = "Search clips, words, faces…", icon = true, grow = true },
			ui.row { gap = "small", pill { label = "Unused", tone = "accent" }, pill { label = "Takes" }, pill { label = "B-roll" } },
		},
		ui.column { gap = "none", scroll = true, grow = true,
			bin_row("kitchen", "Kitchen · take 3", "1:42 · 4K · 25 fps · 3 used", true),
			bin_row("kitchen", "Kitchen · take 5", "0:58 · 4K · 25 fps · 1 used"),
			bin_row("kitchen", "Kitchen · take 4", "1:10 · 4K · 25 fps · unused"),
			bin_row("dough", "Dough fold", "0:21 · 4K · 50 fps"),
			bin_row("oven", "Oven spring", "0:34 · 4K · 50 fps"),
			bin_row("window", "Window light", "0:12 · 4K · 25 fps · unused"),
		},
	}
end

local function agent_panel()
	return ui.column {
		grow = true, gap = "none",
		ui.row { padding = "normal", align = "center", gap = "small",
			ui.text { "Assistant", weight = "semibold" },
			ui.spacer(),
			agent_picker("Codex", "agent-codex"),
		},
		ui.divider(),
		ui.column { grow = true, gap = "normal", padding = "normal", scroll = true,
			chat_message { from = "user", text = "Warm the kitchen shots a touch and lift the shadows." },
			chat_message { author = "Codex", icon = "agent-codex",
				text = "Done on all three camera clips: +300 K, shadows +8. The oven shot already runs warm, so I left it.",
				ui.row { gap = "small",
					ui.button { "Keep", small = true, variant = "outline", msg = "keep" },
					ui.button { "Undo", small = true, variant = "ghost", msg = "undo" },
				},
			},
			insight_note { label = "Spotted", text = "Take 4 has a cleaner reading of “fed last night at ten”.", link = "Swap it in", msg = "swap" },
		},
		ui.column { padding = "normal",
			composer { id = "mockup-edit-composer", placeholder = "Ask about this edit…", send = "send", submit = "send",
				actions = { icon_button { icon = "mic", tooltip = "Talk", size = "small", msg = "talk" } } },
		},
	}
end

local function edit_view()
	local monitor = ui.column {
		grow = true, gap = "small", padding = "normal",
		ui.row { gap = "small", align = "center",
			ui.text { "Program", weight = "semibold", size = "small" },
			pill { label = "Proxy 540p" }, pill { label = "25 fps" }, pill { label = "16:9" },
			ui.spacer(),
			icon_button { icon = "columns-2", tooltip = "Compare with source", size = "small", msg = "compare" },
			icon_button { icon = "scan", tooltip = "Safe areas", size = "small", msg = "safe" },
		},
		frame("oven", { caption = "you get the spring." }),
		transport("00:00:15:05"),
	}
	return ui.column {
		grow = true, gap = "none",
		app_bar("edit"),
		ui.divider(),
		ui.column { grow = true, gap = "none",
			ui.column { grow = true,
				ui.row { grow = true, gap = "none",
					ui.column { width = 300, surface = "sidebar", border = "right", media_bin() },
					ui.column { grow = true, monitor },
					ui.column { width = 340, border = "left", agent_panel() },
				},
			},
			ui.column { height = 250, border = "top",
				ui.column { gap = "none", grow = true,
					timeline_toolbar(ui.button { "Actions", icon = "sparkles", small = true, variant = "outline", msg = "actions" }),
					ui.column { padding = "small", tracks(48) },
				},
			},
		},
		footer(),
	}
end

------------------------------------------------------------------------
-- C: Transcript — edit the words, the picture follows

local function words(list: { any })
	local out = {}
	for _, w in list do
		local text, mark = w, nil
		if type(w) == "table" then
			text, mark = w[1], w[2]
		end
		local style: any = { padding = { 1, 2 }, radius = 3 }
		local tone = nil
		if mark == "cut" then
			style.background = "danger/15"
			tone = "danger"
		elseif mark == "pause" then
			style.background = "muted-foreground/12"
			tone = "muted"
		elseif mark == "agent" then
			style.background = "accent/15"
		elseif mark == "playing" then
			style.background = "warning/30"
		end
		table.insert(out, ui.text { text, tone = tone, style = style })
	end
	return ui.row { wrap = true, gap = "none", table.unpack(out) }
end

local function paragraph(time: string, take: string, list: { any })
	return ui.column { gap = "small",
		ui.row { gap = "small", align = "center",
			ui.text { time, size = "small", tone = "muted", style = { font = "mono" } },
			pill { label = take },
		},
		words(list),
	}
end

local function transcript_view()
	local doc = ui.column {
		grow = true, gap = "large", padding = "large", scroll = true,
		ui.row { gap = "small", align = "center",
			ui.text { "Transcript", size = "large", weight = "bold" },
			ui.spacer(),
			pill { label = "Cut", icon = "scissors", tone = "danger" },
			pill { label = "Pause", icon = "pause" },
			pill { label = "Agent's pick", icon = "sparkles", tone = "accent" },
		},
		paragraph("00:00", "take 3", loose {
			"So ", "this ", "is ", "my ", "6 a.m. ", "loaf. ", { "[0.9 s] ", "pause" },
			"The ", "starter's ", "three ", "years ", "old, ", { "um, ", "cut" }, "fed ", "last ", "night ", "at ", "ten.",
		}),
		paragraph("00:12", "take 3", loose {
			{ "And then you, no wait, ", "cut" }, { "[1.6 s] ", "cut" },
			{ "Twenty ", "agent" }, { "minutes ", "agent" }, { "in, ", "agent" }, { "you ", "playing" }, "get ", "the ", "spring. ",
		}),
		paragraph("00:20", "take 5", loose {
			"That's ", "the ", "one. ", { "[2.4 s] ", "pause" }, { "Okay I think that's it, ", "cut" }, { "is it recording?", "cut" },
		}),
		insight_note { text = "14 filler words and 3 pauses over a second.", link = "Cut them all", msg = "cut-fillers",
			after = "(−4.1 s), or ask for a tighter or looser pace." },
	}
	local side = ui.column {
		grow = true, gap = "normal", padding = "normal",
		frame("oven", { height = 220, caption = "you get the spring." }),
		transport("00:00:15:05"),
		ui.divider(),
		ui.text { "Selected: “Twenty minutes in,”", weight = "semibold", size = "small" },
		key_values { width = 90, rows = loose {
			{ "Source", "Kitchen · take 5 @ 00:41:12" },
			{ "Why", "Take 3 says it twice; take 5 once, cleanly" },
			{ "Covered by", "Oven spring (B-roll)" },
		} },
		ui.row { gap = "small",
			ui.button { "Use take 3", small = true, variant = "outline", msg = "take3" },
			ui.button { "Other takes…", small = true, variant = "ghost", msg = "takes" },
		},
		ui.spacer(),
		composer { id = "mockup-text-composer", placeholder = "“Make the intro punchier”…", send = "send", submit = "send" },
	}
	return ui.column {
		grow = true, gap = "none",
		app_bar("text"),
		ui.divider(),
		ui.row { grow = true, gap = "none",
			ui.column { grow = true, doc },
			ui.column { width = 380, border = "left", side },
		},
		ui.divider(),
		ui.column { padding = "small", tracks(42, { LANES[1], LANES[3], LANES[4], LANES[5] }) },
		footer(),
	}
end

------------------------------------------------------------------------
-- D: Review — the agent's draft as a change set, like a pull request

local CHANGES = loose {
	{ on = true, icon = "scissors", title = "Cut false start", at = "00:12.2 – 00:14.4", delta = "−2.2 s", tone = "danger" },
	{ on = true, icon = "scissors", title = "Close 1.6 s pause", at = "00:14.4", delta = "−1.2 s", tone = "danger" },
	{ on = true, icon = "replace", title = "Swap in take 5 for the ending", at = "00:15.4 – 00:24", delta = "take 3 → 5", tone = "accent" },
	{ on = true, icon = "image", title = "Oven spring over narration", at = "00:14.2", delta = "+ V2", tone = "success" },
	{ on = false, icon = "volume-1", title = "Duck music −14 dB under voice", at = "whole cut", delta = "A2", tone = "warning" },
	{ on = true, icon = "captions", title = "Captions, two lines max", at = "9 cues", delta = "+ CC", tone = "success" },
}

local function change_row(c: any, selected: boolean?)
	return ui.row {
		gap = "normal", align = "center", padding = "small", selected = selected,
		style = { radius = 6, padding = { 6, 8 }, border = selected or false, border_color = "accent/50" },
		checkbox { checked = c.on, msg = "toggle" },
		ui.icon { c.icon, tone = c.tone },
		ui.column { gap = "none", grow = true,
			ui.text { c.title, size = "small", weight = "medium", truncate = true },
			ui.text { c.at, size = "small", tone = "muted", style = { font = "mono" } },
		},
		pill { label = c.delta, tone = c.tone == "warning" and "neutral" or c.tone },
	}
end

local function review_view()
	local list = { }
	for i, c in CHANGES do
		table.insert(list, change_row(c, i == 1))
	end
	local changes = ui.column {
		grow = true, gap = "small", padding = "normal",
		ui.row { gap = "small", align = "center",
			ui.icon { "agent-claude" },
			ui.text { "Draft 3", weight = "semibold" },
			ui.text { "6 changes · 27.4 s → 24.0 s", size = "small" },
		},
		ui.text { "“Hook first, show the dough, end on the oven spring. Caption me.”", size = "small", tone = "muted", lines = 2 },
		ui.divider(),
		ui.column { gap = "none", grow = true, scroll = true, table.unpack(list) },
		ui.row { gap = "small",
			ui.button { "Apply 5", icon = "check", small = true, variant = "primary", msg = "apply" },
			ui.button { "Discard draft", small = true, variant = "ghost", msg = "discard" },
			ui.spacer(),
			ui.button { "Ask for changes", icon = "message-circle", small = true, variant = "outline", msg = "ask" },
		},
	}
	local compare = ui.column {
		grow = true, gap = "small", padding = "normal",
		ui.row { gap = "small", align = "center",
			ui.text { "Cut false start", weight = "semibold" },
			ui.text { "00:12.2 – 00:14.4", size = "small", tone = "muted", style = { font = "mono" } },
			ui.spacer(),
			segmented { small = true, selected = "side", options = loose {
				{ id = "side", label = "Side by side" }, { id = "wipe", label = "Wipe" }, { id = "after", label = "After only" },
			} },
		},
		ui.row { gap = "normal", grow = true,
			frame("kitchen", { label = "Before · take 3", caption = "And then you, no wait…" }),
			frame("oven", { label = "After · draft 3", caption = "Twenty minutes in," }),
		},
		ui.row { gap = "small", align = "center",
			icon_button { icon = "repeat", tooltip = "Loop the change with 2 s around it", size = "small", active = true, msg = "loop" },
			ui.text { "Plays 2 s before and after the change", size = "small" },
			ui.spacer(),
			ui.button { "Restore original", icon = "rotate-ccw", small = true, variant = "ghost", msg = "restore" },
		},
	}
	local drafts = timeline { selected = "d3", mono = false, entries = loose {
		{ id = "d3", day = "Today", time = "06:52", title = "Draft 3 · ending on take 5", detail = "Claude Code · 6 changes", tone = "accent" },
		{ id = "d2", time = "06:47", title = "Draft 2 · tighter intro", detail = "Claude Code · 4 changes" },
		{ id = "you", time = "06:45", title = "You moved the title", detail = "by hand", tone = "success" },
		{ id = "d1", time = "06:41", title = "Draft 1 · first assembly", detail = "Claude Code · 11 changes" },
		{ id = "imp", time = "06:38", title = "Imported 7 clips", detail = "transcribed, 84 stills" },
	} }
	local marks = { CC7 = "added", V22 = "added", V13 = "added", V12 = "removed" }
	return ui.column {
		grow = true, gap = "none",
		app_bar("review"),
		ui.divider(),
		ui.row { grow = true, gap = "none",
			ui.column { width = 380, border = "right", changes },
			ui.column { grow = true, compare },
			ui.column { width = 260, surface = "sidebar", border = "left", ui.column { padding = "normal", gap = "small",
				ui.text { "Drafts", weight = "semibold" }, drafts } },
		},
		ui.divider(),
		ui.row { gap = "small", align = "center", padding = "small",
			ui.text { "Timeline", weight = "semibold", size = "small" },
			pill { label = "added", tone = "success" }, pill { label = "removed", tone = "danger" },
			ui.spacer(),
			slider { label = "Zoom", inline = true, value = 50, label_width = 40, width = 160 },
		},
		ui.column { padding = "small", tracks(48, nil, marks) },
		footer(),
	}
end

return {
	ask = "Cutaway: an agent-first video editor demo, after superolly.app",
	width = 1440,
	variants = {
		{ name = "Talk", note = "Olly's Simple mode: brief in, playable draft out, a checklist of what the agent did.", height = 860, body = talk_view },
		{ name = "Edit", note = "Olly's Advanced mode: bin, program monitor, agent beside it, full multitrack.", height = 860, body = edit_view },
		{ name = "Transcript", note = "Not in Olly: edit by the words; fillers, pauses and the agent's take picks marked inline.", height = 860, body = transcript_view },
		{ name = "Review", note = "Not in Olly: each agent draft is a change set you tick, compare and apply, with draft history.", height = 860, body = review_view },
	},
}
