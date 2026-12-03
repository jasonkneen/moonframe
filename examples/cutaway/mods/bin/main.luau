-- The media bin: the sources the edit uses, with Add to the timeline. It
-- also answers File's Open, Import Media, Save As and the sample edit,
-- which need the system's file panels.

local search_field = use "search-field"
local icon_button = use "icon-button"

-- A sample edit to try the timeline and the assistant on: a 24-second
-- kitchen vlog. Its media are names only (no files), so the preview shows
-- shots by name until real footage is imported.
local function caption(id: string, start: number, duration: number, text: string)
	return { id = id, start = start, duration = duration, text = text }
end

local SAMPLE = {
	version = 1,
	name = "Sourdough, 6 a.m.",
	fps = 25,
	width = 1920,
	height = 1080,
	sample_rate = 48000,
	media = {
		m1 = { path = "/Sample/kitchen-take-3.mov", name = "Kitchen · take 3", duration = 102, fps = 25, width = 3840, height = 2160, video = true, audio = true },
		m2 = { path = "/Sample/kitchen-take-5.mov", name = "Kitchen · take 5", duration = 58, fps = 25, width = 3840, height = 2160, video = true, audio = true },
		m3 = { path = "/Sample/dough-fold.mov", name = "Dough fold", duration = 21, fps = 50, width = 3840, height = 2160, video = true, audio = false },
		m4 = { path = "/Sample/oven-spring.mov", name = "Oven spring", duration = 34, fps = 50, width = 3840, height = 2160, video = true, audio = false },
		m5 = { path = "/Sample/lofi-bed.wav", name = "Lo-fi bed", duration = 180, video = false, audio = true },
	},
	tracks = {
		{ id = "CC", kind = "caption", name = "Captions", clips = {
			caption("c1", 0.4, 1.6, "So this is"),
			caption("c2", 2.0, 1.6, "my 6 a.m. loaf."),
			caption("c3", 3.92, 1.88, "The starter's"),
			caption("c4", 5.8, 2.08, "three years old,"),
			caption("c5", 8.4, 2.2, "fed last night"),
			caption("c6", 10.6, 1.8, "at ten."),
			caption("c7", 15.8, 2.2, "Twenty minutes in,"),
			caption("c8", 18.0, 2.4, "you get the spring."),
			caption("c9", 20.8, 2.6, "That's the one."),
		} },
		{ id = "T1", kind = "title", name = "Titles", clips = {
			{ id = "t1", start = 1.6, duration = 4.4, text = "Sourdough, 6 a.m." },
		} },
		{ id = "V2", kind = "video", name = "B-roll", clips = {
			{ id = "b1", media = "m3", start = 6.2, ["in"] = 3, duration = 4.2 },
			{ id = "b2", media = "m4", start = 14.2, ["in"] = 8, duration = 4.4 },
		} },
		{ id = "V1", kind = "video", name = "Camera", clips = {
			{ id = "v1", media = "m1", start = 0, ["in"] = 12, duration = 8.2, link = "l1" },
			{ id = "v2", media = "m1", start = 8.2, ["in"] = 41, duration = 7.2, link = "l2" },
			{ id = "v3", media = "m2", start = 15.4, ["in"] = 22, duration = 8.6, link = "l3" },
		} },
		{ id = "A1", kind = "audio", name = "Voice", clips = {
			{ id = "a1", media = "m1", start = 0, ["in"] = 12, duration = 8.2, link = "l1" },
			{ id = "a2", media = "m1", start = 8.2, ["in"] = 41, duration = 7.2, link = "l2" },
			{ id = "a3", media = "m2", start = 15.4, ["in"] = 22, duration = 8.6, link = "l3" },
		} },
		{ id = "A2", kind = "audio", name = "Music", clips = {
			{ id = "mu1", media = "m5", start = 0, ["in"] = 0, duration = 24, gain_db = -12 },
		} },
	},
	markers = {
		{ id = "k1", at = 0, label = "hook", tone = "warning" },
	},
}

type State = {
	query: string,
}

local VIDEO_TYPES = { "mov", "mp4", "m4v", "mkv", "webm", "avi", "mxf" }
local AUDIO_TYPES = { "wav", "aif", "aiff", "mp3", "m4a", "aac", "flac" }

local function file_name(path: string): string
	return string.match(path, "([^/]+)$") or path
end

local function stem(path: string): string
	local name = file_name(path)
	return string.match(name, "^(.*)%.[^.]+$") or name
end

local function is_audio(path: string): boolean
	local ext = string.lower(string.match(path, "%.([^.]+)$") or "")
	return table.find(AUDIO_TYPES, ext) ~= nil
end

local function clock(t: number?): string
	if not t then
		return "–:––"
	end
	return string.format("%d:%02d", math.floor(t / 60), math.floor(t % 60))
end

-- Operations putting `id` at the end of the camera track, with its sound
-- linked on the first audio track (sound alone goes to the first audio).
local function append_ops(doc: any, id: string, media: any): { any }
	local video, audio = nil, nil
	for _, track in doc.tracks do
		if track.kind == "video" then
			video = track
		elseif track.kind == "audio" and audio == nil then
			audio = track
		end
	end
	local length = media.duration or 5
	local ends = 0
	for _, track in { video, audio } do
		for _, clip in track and track.clips or {} do
			ends = math.max(ends, clip.start + clip.duration)
		end
	end
	local link = `l-{id}-{math.floor(ends * 100)}`
	local ops: { any } = {}
	if media.video ~= false and video and not is_audio(media.path) then
		table.insert(ops, { op = "insert", track = video.id, clip = { id = "", media = id, start = ends, ["in"] = 0, duration = length, link = link } })
	end
	if audio and media.audio ~= false then
		table.insert(ops, { op = "insert", track = audio.id, clip = { id = "", media = id, start = ends, ["in"] = 0, duration = length, link = link } })
	end
	return ops
end

return mod<<State>> {
	region = "bin",

	init = function(previous)
		return { query = (previous and previous.query) or "" }
	end,

	update = function(state, msg)
		if msg == "import" then
			local types = table.clone(VIDEO_TYPES)
			table.move(AUDIO_TYPES, 1, #AUDIO_TYPES, #types + 1, types)
			return state, { { to = "app:pick", msg = { kind = "open", types = types, multiple = true, reply = { imported = true } } } }
		elseif msg == "open" then
			return state, { { to = "app:pick", msg = { kind = "open", types = { "json" }, reply = { opened = true } } } }
		elseif msg == "save-as" then
			return state, { { to = "app:pick", msg = { kind = "save", name = "Untitled.json", reply = { saved = true } } } }
		elseif msg == "sample" then
			return state, { send "provider:edit" { load = SAMPLE } }
		elseif type(msg) == "table" then
			if msg.msg == "query" then
				state.query = msg.value or ""
			elseif msg.imported and msg.paths then
				local ops: { any } = {}
				for _, path in msg.paths do
					local audio = is_audio(path)
					table.insert(ops, { op = "add_media", id = "", media = { path = path, name = stem(path), video = not audio, audio = true } })
				end
				return state, { send "provider:edit" { apply = ops, label = `Import {#ops} file{if #ops == 1 then "" else "s"}` } }
			elseif msg.opened and msg.paths and msg.paths[1] then
				return state, { send "provider:edit" { open = msg.paths[1] } }
			elseif msg.saved and msg.path then
				return state, { send "provider:edit" { save = msg.path } }
			end
		end
		return state
	end,

	view = function(state, app)
		local edit = app.edit
		if not edit then
			return ui.column { grow = true }
		end
		local media = edit.document.media or {}
		local used: { [string]: number } = {}
		for _, track in edit.document.tracks do
			for _, clip in track.clips do
				if clip.media then
					used[clip.media] = (used[clip.media] or 0) + 1
				end
			end
		end
		local ids: { string } = {}
		for id, m in media do
			local name = string.lower(m.name or m.path)
			if state.query == "" or string.find(name, string.lower(state.query), 1, true) then
				table.insert(ids, id)
			end
		end
		table.sort(ids, function(a, b)
			return string.lower(media[a].name or media[a].path) < string.lower(media[b].name or media[b].path)
		end)
		local rows: { any } = {}
		for _, id in ids do
			local m = media[id]
			local detail = { clock(m.duration) }
			if m.width and m.height then
				table.insert(detail, `{m.width}×{m.height}`)
			end
			if m.fps then
				table.insert(detail, `{m.fps} fps`)
			end
			table.insert(detail, if used[id] then `{used[id]} used` else "unused")
			table.insert(rows, ui.row {
				gap = "normal",
				align = "center",
				class = "bin-row",
				ui.column { width = 56, height = 32, class = "shot-frame", justify = "center", align = "center", ui.icon { if is_audio(m.path) then "audio-lines" else "film", tone = "muted" } },
				ui.column {
					grow = true,
					gap = "none",
					ui.text { m.name or stem(m.path), size = "small", weight = "medium", truncate = true },
					ui.text { table.concat(detail, " · "), size = "small", tone = "muted", truncate = true },
				},
				icon_button {
					icon = "plus",
					tooltip = "Add to the end of the edit",
					size = "small",
					to = "provider:edit",
					msg = { apply = append_ops(edit.document, id, m), label = `Add {m.name or stem(m.path)}` },
				},
			})
		end
		return ui.column {
			grow = true,
			gap = "small",
			padding = "normal",
			ui.row {
				gap = "small",
				align = "center",
				ui.text { "Media", weight = "semibold" },
				ui.badge(tostring(#rows)),
				ui.spacer(),
				icon_button { icon = "folder-open", tooltip = "Import media (⌘I)", size = "small", msg = "import" },
			},
			search_field { id = "bin-search", placeholder = "Search media…", icon = true, change = "query", value = state.query },
			if #rows == 0
				then ui.column {
					grow = true,
					justify = "center",
					align = "center",
					gap = "small",
					ui.text { "No media yet", tone = "muted" },
					ui.button { "Import Media…", small = true, variant = "outline", msg = "import" },
					ui.button { "Open the Sample Edit", small = true, variant = "ghost", msg = "sample" },
				}
				else ui.column { grow = true, gap = "none", scroll = true, table.unpack(rows) },
		}
	end,
}
